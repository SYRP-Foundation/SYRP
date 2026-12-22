//! `JackDeviceType`: one JACK server, its ports and their connections.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::server::{ClientEvents, JackClient, JackServer, lock};
use crate::{JackError, JackPort};

/// How a [`JackDeviceType`] reaches its server and names its clients.
/// ```
/// use syrp_audio_jack::JackOptions;
/// let o = JackOptions::new().with_client_name("My Synth").with_auto_connect(false);
/// assert_eq!((o.client_name(), o.server_name(), o.auto_connect()), ("My Synth", None, false));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JackOptions {
    client_name: String,
    server_name: Option<String>,
    auto_connect: bool,
}

impl JackOptions {
    /// Client name `Syrp`, JACK's default server, automatic connections.
    /// ```
    /// assert!(syrp_audio_jack::JackOptions::new().auto_connect());
    /// ```
    #[must_use]
    pub fn new() -> Self {
        JackOptions {
            client_name: "Syrp".to_owned(),
            server_name: None,
            auto_connect: true,
        }
    }

    /// The name other JACK applications see. The server appends a suffix if it is taken.
    /// ```
    /// let o = syrp_audio_jack::JackOptions::new().with_client_name("Synth");
    /// assert_eq!(o.client_name(), "Synth");
    /// ```
    #[must_use]
    pub fn with_client_name(mut self, name: impl Into<String>) -> Self {
        self.client_name = name.into();
        self
    }

    /// Uses the server started with this name (`jackd -n`) instead of the default one. A process
    /// can use one server at a time: libjack's state is process-wide.
    /// ```
    /// let o = syrp_audio_jack::JackOptions::new().with_server_name("studio");
    /// assert_eq!(o.server_name(), Some("studio"));
    /// ```
    #[must_use]
    pub fn with_server_name(mut self, name: impl Into<String>) -> Self {
        self.server_name = Some(name.into());
        self
    }

    /// Whether opening a device connects its ports to the device's ports. Turn it off for
    /// applications that route themselves.
    /// ```
    /// assert!(!syrp_audio_jack::JackOptions::new().with_auto_connect(false).auto_connect());
    /// ```
    #[must_use]
    pub fn with_auto_connect(mut self, on: bool) -> Self {
        self.auto_connect = on;
        self
    }

    /// The requested client name.
    /// ```
    /// assert_eq!(syrp_audio_jack::JackOptions::new().client_name(), "Syrp");
    /// ```
    #[must_use]
    pub fn client_name(&self) -> &str {
        &self.client_name
    }

    /// The server's name, or `None` for JACK's default server.
    /// ```
    /// assert_eq!(syrp_audio_jack::JackOptions::new().server_name(), None);
    /// ```
    #[must_use]
    pub fn server_name(&self) -> Option<&str> {
        self.server_name.as_deref()
    }

    /// Whether ports connect automatically.
    /// ```
    /// assert!(syrp_audio_jack::JackOptions::new().auto_connect());
    /// ```
    #[must_use]
    pub fn auto_connect(&self) -> bool {
        self.auto_connect
    }
}

impl Default for JackOptions {
    fn default() -> Self {
        Self::new()
    }
}

/// The events of the control client, which has no ports, so its cycles do nothing.
struct ControlEvents {
    alive: AtomicBool,
}

impl ClientEvents for ControlEvents {
    fn shutdown(&self) {
        self.alive.store(false, Ordering::Release);
    }
}

struct Control {
    client: Box<dyn JackClient>,
    events: Arc<ControlEvents>,
}

/// The JACK backend: one server, its ports and their connections.
///
/// libjack is loaded at run time. The server is contacted on first use, and again after it was
/// restarted.
/// ```
/// use syrp_audio_jack::JackDeviceType;
/// let jack = JackDeviceType::new();
/// for port in jack.ports().unwrap_or_default() {
///     println!("{}", port.name());
/// }
/// ```
pub struct JackDeviceType {
    server: Arc<dyn JackServer>,
    options: JackOptions,
    /// The client used to list and connect ports; opened on first use, reopened after a loss.
    control: Mutex<Option<Control>>,
}

impl JackDeviceType {
    /// The backend with default [`JackOptions`]. Does not contact the server yet.
    /// ```
    /// let _jack = syrp_audio_jack::JackDeviceType::new();
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::with_options(JackOptions::new())
    }

    /// The backend with these options.
    /// ```
    /// use syrp_audio_jack::{JackDeviceType, JackOptions};
    /// let _jack = JackDeviceType::with_options(JackOptions::new().with_client_name("Synth"));
    /// ```
    #[must_use]
    pub fn with_options(options: JackOptions) -> Self {
        #[cfg(target_os = "linux")]
        let server = Arc::new(crate::sys::LibJack::new(options.server_name.clone()));
        #[cfg(not(target_os = "linux"))]
        let server = Arc::new(crate::server::NoServer);
        Self::with_server(server, options)
    }

    pub(crate) fn with_server(server: Arc<dyn JackServer>, options: JackOptions) -> Self {
        JackDeviceType {
            server,
            options,
            control: Mutex::new(None),
        }
    }

    /// Checks that a server can be reached, and says why not.
    ///
    /// # Errors
    /// [`JackError::Unavailable`] without libjack, [`JackError::ServerNotRunning`] without a
    /// server, [`JackError::ClientRefused`] if the server turned the client away,
    /// [`JackError::OtherServerInUse`] while this process has clients on another server.
    /// ```
    /// match syrp_audio_jack::JackDeviceType::new().probe() {
    ///     Ok(()) => println!("JACK is running"),
    ///     Err(e) => println!("{e}"),
    /// }
    /// ```
    pub fn probe(&self) -> Result<(), JackError> {
        self.with_control(|_| ())
    }

    /// Every audio port on the server, ours included, in the server's order.
    ///
    /// # Errors
    /// As [`probe`](Self::probe).
    /// ```
    /// use syrp_audio_jack::JackDeviceType;
    /// let jack = JackDeviceType::new();
    /// assert_eq!(jack.ports().is_ok(), jack.probe().is_ok());
    /// ```
    pub fn ports(&self) -> Result<Vec<JackPort>, JackError> {
        self.with_control(|c| c.ports())
    }

    /// Connects two ports of any clients by full name; audio flows from `source` to
    /// `destination`. Connecting connected ports again does nothing.
    ///
    /// # Errors
    /// As [`probe`](Self::probe), and [`JackError::Connection`] if a port does not exist or
    /// has the wrong direction.
    /// ```
    /// let jack = syrp_audio_jack::JackDeviceType::new();
    /// assert!(jack.connect("nobody:out", "nobody:in").is_err());
    /// ```
    pub fn connect(&self, source: &str, destination: &str) -> Result<(), JackError> {
        self.with_control(|c| c.connect(source, destination))?
    }

    /// Removes a connection made by anyone.
    ///
    /// # Errors
    /// As [`probe`](Self::probe), and [`JackError::Connection`] if the ports are not connected.
    /// ```
    /// let jack = syrp_audio_jack::JackDeviceType::new();
    /// assert!(jack.disconnect("nobody:out", "nobody:in").is_err());
    /// ```
    pub fn disconnect(&self, source: &str, destination: &str) -> Result<(), JackError> {
        self.with_control(|c| c.disconnect(source, destination))?
    }

    /// Runs `f` with the control client, opening it if needed.
    fn with_control<R>(&self, f: impl FnOnce(&dyn JackClient) -> R) -> Result<R, JackError> {
        let mut control = lock(&self.control);
        if control
            .as_ref()
            .is_some_and(|c| !c.events.alive.load(Ordering::Acquire))
        {
            *control = None;
        }
        let c = match &mut *control {
            Some(c) => c,
            empty => {
                let events = Arc::new(ControlEvents {
                    alive: AtomicBool::new(true),
                });
                let name = format!("{} control", self.options.client_name);
                let mut client = self.server.open_client(&name, events.clone())?;
                // JACK reports a shutdown only to active clients.
                client.activate()?;
                empty.insert(Control { client, events })
            }
        };
        Ok(f(&*c.client))
    }
}

impl Default for JackDeviceType {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for JackDeviceType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JackDeviceType")
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}
