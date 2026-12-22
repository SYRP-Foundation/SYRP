//! Ports as the server lists them.

/// Which way audio flows through a port, seen from the client that owns it.
/// ```
/// // A sound card's playback connector receives audio from applications.
/// let playback = syrp_audio_jack::PortDirection::Input;
/// assert_ne!(playback, syrp_audio_jack::PortDirection::Output);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PortDirection {
    /// The port receives audio; it can be the destination of a connection.
    Input,
    /// The port sends audio; it can be the source of a connection.
    Output,
}

/// One audio port on a JACK server, from
/// [`JackDeviceType::ports`](crate::JackDeviceType::ports).
/// ```
/// use syrp_audio_jack::JackDeviceType;
/// for port in JackDeviceType::new().ports().unwrap_or_default() {
///     println!("{} ({:?}, hardware: {})", port.name(), port.direction(), port.is_physical());
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct JackPort {
    name: String,
    direction: PortDirection,
    physical: bool,
}

impl JackPort {
    pub(crate) fn new(name: String, direction: PortDirection, physical: bool) -> Self {
        JackPort {
            name,
            direction,
            physical,
        }
    }

    /// The full name, `client:port`, which
    /// [`connect`](crate::JackDeviceType::connect) takes.
    /// ```
    /// let ports = syrp_audio_jack::JackDeviceType::new().ports().unwrap_or_default();
    /// assert!(ports.iter().all(|p| p.name().contains(':')));
    /// ```
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Which way audio flows through it.
    /// ```
    /// # use syrp_audio_jack::{JackDeviceType, PortDirection};
    /// let ports = JackDeviceType::new().ports().unwrap_or_default();
    /// let _sources = ports.iter().filter(|p| p.direction() == PortDirection::Output).count();
    /// ```
    #[must_use]
    pub fn direction(&self) -> PortDirection {
        self.direction
    }

    /// Whether the port stands for a hardware connector.
    /// ```
    /// let ports = syrp_audio_jack::JackDeviceType::new().ports().unwrap_or_default();
    /// let _hardware = ports.iter().filter(|p| p.is_physical()).count();
    /// ```
    #[must_use]
    pub fn is_physical(&self) -> bool {
        self.physical
    }
}
