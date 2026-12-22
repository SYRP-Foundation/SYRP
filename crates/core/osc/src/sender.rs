// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`OscSender`].

use std::net::ToSocketAddrs;
use std::sync::Arc;

use syrp_net::{DatagramSocket, SocketOptions};

use crate::{OscBundle, OscError, OscMessage, OscPacket};

/// The largest packet that is sent: the most one UDP datagram over IPv4 can carry. A network
/// may fragment or drop datagrams well below this.
///
/// ```
/// assert_eq!(syrp_osc::MAX_PACKET_SIZE, 65_507);
/// ```
pub const MAX_PACKET_SIZE: usize = 65_507;

/// Sends OSC packets over UDP (JUCE's `OSCSender`).
///
/// ```
/// use syrp_osc::{OscMessage, OscReceiver, OscSender};
/// let mut receiver = OscReceiver::new();
/// receiver.connect(0)?;
/// let mut sender = OscSender::new();
/// sender.connect("127.0.0.1", receiver.bound_port().expect("bound"))?;
/// sender.send(&OscMessage::parse("/hello")?)?;
/// # Ok::<(), syrp_osc::OscError>(())
/// ```
#[doc(alias = "OSCSender")]
#[derive(Debug, Default)]
pub struct OscSender {
    target: Option<Target>,
}

#[derive(Debug)]
struct Target {
    socket: Arc<DatagramSocket>,
    host: String,
    port: u16,
}

impl OscSender {
    /// A sender with no target.
    ///
    /// ```
    /// assert!(!syrp_osc::OscSender::new().is_connected());
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a socket and aims it at `host` (a name or an IPv4 address) and `port`,
    /// replacing any earlier target. UDP has no handshake, so this succeeds whether or not
    /// anything listens there. A name is looked up once, here.
    ///
    /// # Errors
    /// [`OscError::UnknownHost`] when `host` has no IPv4 address, [`OscError::Network`] when
    /// the socket cannot be created.
    ///
    /// ```
    /// syrp_osc::OscSender::new().connect("127.0.0.1", 9000)?;
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    pub fn connect(&mut self, host: &str, port: u16) -> Result<(), OscError> {
        // Some systems limit a datagram to the send buffer's size.
        let options = SocketOptions::new().with_send_buffer_size(1 << 16);
        let socket = DatagramSocket::new_with_options(false, options)?;
        self.connect_to_socket(socket, host, port)
    }

    /// [`connect`](Self::connect) through a socket you set up, for example one with
    /// broadcasting enabled, or one shared with an [`OscReceiver`](crate::OscReceiver).
    ///
    /// # Errors
    /// [`OscError::UnknownHost`] when `host` has no IPv4 address.
    ///
    /// ```
    /// use syrp_net::DatagramSocket;
    /// let socket = DatagramSocket::new(true)?;
    /// syrp_osc::OscSender::new().connect_to_socket(socket, "127.0.0.1", 9000)?;
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    #[doc(alias = "connectToSocket")]
    pub fn connect_to_socket(
        &mut self,
        socket: impl Into<Arc<DatagramSocket>>,
        host: &str,
        port: u16,
    ) -> Result<(), OscError> {
        let unknown = || OscError::UnknownHost {
            host: host.to_owned(),
        };
        let mut addresses = (host, port).to_socket_addrs().map_err(|_| unknown())?;
        let address = addresses.find(|a| a.is_ipv4()).ok_or_else(unknown)?;
        self.target = Some(Target {
            socket: socket.into(),
            host: address.ip().to_string(),
            port,
        });
        Ok(())
    }

    /// Whether there is a target.
    ///
    /// ```
    /// let mut s = syrp_osc::OscSender::new();
    /// s.connect("127.0.0.1", 9000)?;
    /// assert!(s.is_connected());
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.target.is_some()
    }

    /// Sends one message to the target.
    ///
    /// # Errors
    /// [`OscError::NotConnected`], [`OscError::PacketTooLarge`], [`OscError::Network`], or as
    /// [`OscPacket::encode`].
    ///
    /// ```
    /// let mut s = syrp_osc::OscSender::new();
    /// let m = syrp_osc::OscMessage::parse("/a")?;
    /// assert_eq!(s.send(&m), Err(syrp_osc::OscError::NotConnected));
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    pub fn send(&self, message: &OscMessage) -> Result<(), OscError> {
        let target = self.target.as_ref().ok_or(OscError::NotConnected)?;
        write(
            &target.socket,
            &target.host,
            target.port,
            &message.encode()?,
        )
    }

    /// Sends one bundle to the target.
    ///
    /// # Errors
    /// As [`send`](Self::send).
    ///
    /// ```
    /// let mut s = syrp_osc::OscSender::new();
    /// s.connect("127.0.0.1", 9000)?;
    /// s.send_bundle(&syrp_osc::OscBundle::default())?;
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    pub fn send_bundle(&self, bundle: &OscBundle) -> Result<(), OscError> {
        let target = self.target.as_ref().ok_or(OscError::NotConnected)?;
        write(&target.socket, &target.host, target.port, &bundle.encode()?)
    }

    /// Sends `packet` somewhere else, through the connected socket.
    ///
    /// # Errors
    /// As [`send`](Self::send); a `host` that does not resolve is [`OscError::Network`].
    ///
    /// ```
    /// use syrp_osc::{OscMessage, OscSender};
    /// let mut s = OscSender::new();
    /// s.connect("127.0.0.1", 9000)?;
    /// s.send_to("127.0.0.1", 9001, &OscMessage::parse("/a")?.into())?;
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    #[doc(alias = "sendToIPAddress")]
    pub fn send_to(&self, host: &str, port: u16, packet: &OscPacket) -> Result<(), OscError> {
        let target = self.target.as_ref().ok_or(OscError::NotConnected)?;
        write(&target.socket, host, port, &packet.encode()?)
    }

    /// Forgets the target. A socket the sender created is closed.
    ///
    /// ```
    /// let mut s = syrp_osc::OscSender::new();
    /// s.connect("127.0.0.1", 9000)?;
    /// s.disconnect();
    /// assert!(!s.is_connected());
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    pub fn disconnect(&mut self) {
        self.target = None;
    }
}

fn write(socket: &DatagramSocket, host: &str, port: u16, bytes: &[u8]) -> Result<(), OscError> {
    if bytes.len() > MAX_PACKET_SIZE {
        return Err(OscError::PacketTooLarge { size: bytes.len() });
    }
    socket.write(host, port, bytes)?;
    Ok(())
}
