// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`OscReceiver`] and its listener list, [`OscListeners`].

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use syrp_loop_api::{MessageThread, Task, TaskSender};
use syrp_net::{DatagramSocket, NetError, Readiness, SocketOptions};

use crate::{OscAddress, OscError, OscMessage, OscPacket};

/// How often the receiver thread checks whether it should stop.
const POLL: Duration = Duration::from_millis(20);

/// Names a listener, for [`OscListeners::remove`].
///
/// ```
/// let listeners = syrp_osc::OscReceiver::new().listeners();
/// let id = listeners.add(|_packet| {});
/// assert!(listeners.remove(id));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ListenerId(u64);

type Run = Box<dyn FnMut(Option<&MessageThread<'_>>, &OscPacket, &AtomicBool) + Send>;
type ErrorHandler = Box<dyn FnMut(&[u8], &OscError) + Send>;

struct Entry {
    id: u64,
    filter: Option<OscAddress>,
    /// `None` for a realtime listener.
    sender: Option<TaskSender>,
    removed: AtomicBool,
    run: Mutex<Run>,
}

impl Entry {
    fn invoke(&self, thread: Option<&MessageThread<'_>>, packet: &OscPacket) {
        if self.removed.load(Ordering::Acquire) {
            return;
        }
        // Held only by a callback that re-entered its own delivery: that one is skipped.
        let mut run = match self.run.try_lock() {
            Ok(run) => run,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        run(thread, packet, &self.removed);
    }
}

#[derive(Default)]
struct Registry {
    entries: Mutex<Vec<Arc<Entry>>>,
    error_handler: Mutex<Option<ErrorHandler>>,
    next_id: AtomicU64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether any message in `packet`, however deeply nested, is aimed at `address`.
fn aims_at(packet: &OscPacket, address: &OscAddress) -> bool {
    match packet {
        OscPacket::Message(m) => m.address_pattern().matches(address),
        OscPacket::Bundle(b) => b.elements().iter().any(|e| aims_at(e, address)),
    }
}

fn each_match(
    packet: &OscPacket,
    address: &OscAddress,
    removed: &AtomicBool,
    f: &mut impl FnMut(&OscMessage),
) {
    match packet {
        OscPacket::Message(m) => {
            if m.address_pattern().matches(address) && !removed.load(Ordering::Acquire) {
                f(m);
            }
        }
        OscPacket::Bundle(b) => {
            for element in b.elements() {
                each_match(element, address, removed, f);
            }
        }
    }
}

/// The listeners of one [`OscReceiver`]. Clones share the list, so a callback can hold one
/// and add or remove listeners; a change takes effect from the next packet, except that a
/// removed listener is not called again, even for a delivery already queued. Removing from
/// another thread does not wait for a call that is already running.
///
/// Listeners stay across [`disconnect`](OscReceiver::disconnect) and are all removed when the
/// receiver is dropped. *Realtime* listeners run on the receiver thread and must be quick.
/// *Message-thread* listeners get each packet as a task posted to a [`TaskSender`], in
/// arrival order. Address listeners get every matching message, including those inside
/// bundles (Syrp's choice); plain listeners get each packet whole.
///
/// ```
/// use syrp_loop_api::{ManualLoop, MessageLoop};
/// use syrp_osc::{OscAddress, OscReceiver};
/// let ui = ManualLoop::new();
/// let listeners = OscReceiver::new().listeners();
/// listeners.add_for_address(OscAddress::new("/a")?, |_message| {});
/// listeners.add_on_message_thread(ui.task_sender(), |_thread, _packet| {});
/// # Ok::<(), syrp_osc::OscError>(())
/// ```
#[derive(Clone, Default)]
pub struct OscListeners(Arc<Registry>);

impl std::fmt::Debug for OscListeners {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = lock(&self.0.entries).len();
        f.debug_struct("OscListeners").field("len", &count).finish()
    }
}

impl OscListeners {
    fn insert(
        &self,
        filter: Option<OscAddress>,
        sender: Option<TaskSender>,
        run: Run,
    ) -> ListenerId {
        let id = self.0.next_id.fetch_add(1, Ordering::Relaxed);
        lock(&self.0.entries).push(Arc::new(Entry {
            id,
            filter,
            sender,
            removed: AtomicBool::new(false),
            run: Mutex::new(run),
        }));
        ListenerId(id)
    }

    /// Adds a realtime listener for every packet.
    ///
    /// ```
    /// syrp_osc::OscReceiver::new().listeners().add(|packet| drop(packet.clone()));
    /// ```
    #[doc(alias = "addListener")]
    pub fn add(&self, mut f: impl FnMut(&OscPacket) + Send + 'static) -> ListenerId {
        self.insert(None, None, Box::new(move |_, packet, _| f(packet)))
    }

    /// Adds a realtime listener for messages whose pattern matches `address`.
    ///
    /// ```
    /// let listeners = syrp_osc::OscReceiver::new().listeners();
    /// listeners.add_for_address("/gain".parse()?, |m| println!("{:?}", m.arguments()));
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    pub fn add_for_address(
        &self,
        address: OscAddress,
        mut f: impl FnMut(&OscMessage) + Send + 'static,
    ) -> ListenerId {
        let filter = address.clone();
        let run: Run = Box::new(move |_, packet, removed| {
            each_match(packet, &address, removed, &mut f);
        });
        self.insert(Some(filter), None, run)
    }

    /// Adds a message-thread listener for every packet.
    ///
    /// ```
    /// use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let ui = ManualLoop::new();
    /// let listeners = syrp_osc::OscReceiver::new().listeners();
    /// listeners.add_on_message_thread(ui.task_sender(), |_thread, _packet| {});
    /// ```
    pub fn add_on_message_thread(
        &self,
        sender: TaskSender,
        mut f: impl FnMut(&MessageThread<'_>, &OscPacket) + Send + 'static,
    ) -> ListenerId {
        let run: Run = Box::new(move |thread, packet, _| {
            if let Some(thread) = thread {
                f(thread, packet);
            }
        });
        self.insert(None, Some(sender), run)
    }

    /// Adds a message-thread listener for messages whose pattern matches `address`.
    ///
    /// ```
    /// use syrp_loop_api::{ManualLoop, MessageLoop};
    /// let ui = ManualLoop::new();
    /// let listeners = syrp_osc::OscReceiver::new().listeners();
    /// let address = "/a".parse()?;
    /// listeners.add_for_address_on_message_thread(ui.task_sender(), address, |_thread, _m| {});
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    pub fn add_for_address_on_message_thread(
        &self,
        sender: TaskSender,
        address: OscAddress,
        mut f: impl FnMut(&MessageThread<'_>, &OscMessage) + Send + 'static,
    ) -> ListenerId {
        let filter = address.clone();
        let run: Run = Box::new(move |thread, packet, removed| {
            if let Some(thread) = thread {
                each_match(packet, &address, removed, &mut |m| f(thread, m));
            }
        });
        self.insert(Some(filter), Some(sender), run)
    }

    /// Removes a listener, and says whether it was there.
    ///
    /// ```
    /// let listeners = syrp_osc::OscReceiver::new().listeners();
    /// let id = listeners.add(|_| {});
    /// assert!(listeners.remove(id));
    /// assert!(!listeners.remove(id));
    /// ```
    #[doc(alias = "removeListener")]
    pub fn remove(&self, id: ListenerId) -> bool {
        let removed = {
            let mut entries = lock(&self.0.entries);
            let at = entries.iter().position(|e| e.id == id.0);
            at.map(|at| entries.remove(at))
        };
        // Dropped outside the lock: the callback's captures may use this list.
        removed
            .map(|entry| entry.removed.store(true, Ordering::Release))
            .is_some()
    }

    /// Sets the callback for datagrams that are not OSC packets, which are otherwise dropped
    /// silently. It runs on the receiver thread and replaces any earlier one. Do not call
    /// this from inside the handler itself.
    ///
    /// ```
    /// let listeners = syrp_osc::OscReceiver::new().listeners();
    /// listeners.set_format_error_handler(|bytes, error| eprintln!("{}: {error}", bytes.len()));
    /// ```
    #[doc(alias = "registerFormatErrorHandler")]
    pub fn set_format_error_handler(&self, f: impl FnMut(&[u8], &OscError) + Send + 'static) {
        *lock(&self.0.error_handler) = Some(Box::new(f));
    }

    fn clear(&self) {
        let entries = std::mem::take(&mut *lock(&self.0.entries));
        for entry in &entries {
            entry.removed.store(true, Ordering::Release);
        }
        let handler = lock(&self.0.error_handler).take();
        drop(handler);
    }

    /// Runs on the receiver thread. A panicking callback does not stop the thread.
    fn deliver(&self, bytes: &[u8]) {
        let packet = match OscPacket::decode(bytes) {
            Ok(packet) => Arc::new(packet),
            Err(error) => {
                if let Some(handler) = lock(&self.0.error_handler).as_mut() {
                    drop(catch_unwind(AssertUnwindSafe(|| handler(bytes, &error))));
                }
                return;
            }
        };
        let entries = lock(&self.0.entries).clone();
        for entry in entries {
            if entry.filter.as_ref().is_some_and(|a| !aims_at(&packet, a)) {
                continue;
            }
            match entry.sender.clone() {
                None => drop(catch_unwind(AssertUnwindSafe(|| {
                    entry.invoke(None, &packet)
                }))),
                Some(sender) => {
                    let packet = Arc::clone(&packet);
                    sender.post(Task::new(move |thread| entry.invoke(Some(thread), &packet)));
                }
            }
        }
    }
}

/// Receives OSC packets over UDP on its own thread (JUCE's `OSCReceiver`).
///
/// ```
/// let mut receiver = syrp_osc::OscReceiver::new();
/// receiver.listeners().add(|packet| println!("{packet:?}"));
/// receiver.connect(0)?;
/// receiver.disconnect();
/// # Ok::<(), syrp_osc::OscError>(())
/// ```
#[doc(alias = "OSCReceiver")]
#[derive(Debug, Default)]
pub struct OscReceiver {
    listeners: OscListeners,
    active: Option<Active>,
}

#[derive(Debug)]
struct Active {
    socket: Arc<DatagramSocket>,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl OscReceiver {
    /// A receiver that is not listening yet.
    ///
    /// ```
    /// assert_eq!(syrp_osc::OscReceiver::new().bound_port(), None);
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The listener list, to add to or to hand to a callback.
    ///
    /// ```
    /// syrp_osc::OscReceiver::new().listeners().add(|_| {});
    /// ```
    #[must_use]
    pub fn listeners(&self) -> OscListeners {
        self.listeners.clone()
    }

    /// Listens on UDP `port` (0 picks a free one) on every IPv4 interface, after
    /// disconnecting from any earlier socket.
    ///
    /// # Errors
    /// [`OscError::Network`] when the port cannot be bound, [`OscError::Thread`].
    ///
    /// ```
    /// let mut r = syrp_osc::OscReceiver::new();
    /// r.connect(0)?;
    /// assert!(r.bound_port().is_some());
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    pub fn connect(&mut self, port: u16) -> Result<(), OscError> {
        self.disconnect();
        let options = SocketOptions::new().with_receive_buffer_size(1 << 18);
        let socket = DatagramSocket::new_with_options(false, options)?;
        socket.bind_to_port(port, "")?;
        self.connect_to_socket(socket)
    }

    /// Listens on a socket you have already bound, for example to one interface or a
    /// multicast group. The socket is left open on disconnect.
    ///
    /// # Errors
    /// [`OscError::NotConnected`] when the socket is not bound, [`OscError::Thread`].
    ///
    /// ```
    /// use syrp_net::DatagramSocket;
    /// let socket = DatagramSocket::new(false)?;
    /// socket.bind_to_port(0, "127.0.0.1")?;
    /// syrp_osc::OscReceiver::new().connect_to_socket(socket)?;
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    #[doc(alias = "connectToSocket")]
    pub fn connect_to_socket(
        &mut self,
        socket: impl Into<Arc<DatagramSocket>>,
    ) -> Result<(), OscError> {
        self.disconnect();
        let socket = socket.into();
        if socket.bound_port().is_none() {
            return Err(OscError::NotConnected);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (reader, flag, listeners) = (socket.clone(), stop.clone(), self.listeners.clone());
        let thread = thread::Builder::new()
            .name("syrp-osc".to_owned())
            .spawn(move || receive(&reader, &flag, &listeners))
            .map_err(|e| OscError::Thread { kind: e.kind() })?;
        self.active = Some(Active {
            socket,
            stop,
            thread,
        });
        Ok(())
    }

    /// The local port while listening.
    ///
    /// ```
    /// let mut r = syrp_osc::OscReceiver::new();
    /// r.connect(0)?;
    /// assert_ne!(r.bound_port(), Some(0));
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    #[must_use]
    pub fn bound_port(&self) -> Option<u16> {
        self.active.as_ref()?.socket.bound_port()
    }

    /// Stops listening and joins the receiver thread. Tasks already posted to a message
    /// thread still run.
    ///
    /// ```
    /// let mut r = syrp_osc::OscReceiver::new();
    /// r.connect(0)?;
    /// r.disconnect();
    /// assert_eq!(r.bound_port(), None);
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    pub fn disconnect(&mut self) {
        if let Some(active) = self.active.take() {
            active.stop.store(true, Ordering::Release);
            // A realtime callback that owns the receiver cannot join its own thread.
            if active.thread.thread().id() != thread::current().id() {
                drop(active.thread.join());
            }
        }
    }
}

impl Drop for OscReceiver {
    fn drop(&mut self) {
        self.disconnect();
        self.listeners.clear();
    }
}

fn receive(socket: &DatagramSocket, stop: &AtomicBool, listeners: &OscListeners) {
    // Larger than any IPv4 datagram, so nothing is truncated.
    let mut buffer = vec![0; 1 << 16];
    while !stop.load(Ordering::Acquire) {
        let read = match socket.wait_until_ready(true, Some(POLL)) {
            Ok(Readiness::TimedOut) => continue,
            Ok(_) => socket.read(&mut buffer, false),
            Err(error) => Err(error),
        };
        match read {
            // Port 0 means nothing was there; a real datagram has its sender's port.
            Ok((_, _, 0)) => {}
            Ok((length, ..)) => listeners.deliver(&buffer[..length]),
            Err(NetError::Closed) => break,
            // For example Windows reporting an unreachable peer of an earlier send.
            Err(_) => thread::sleep(POLL),
        }
    }
}
