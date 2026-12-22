// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! rtkit over the system bus. The interface is the one rtkit's README and its D-Bus
//! introspection file describe.

use std::io::ErrorKind;
use std::time::Duration;

use zbus::{Connection, DBusError, OwnedVariant, connection, fdo};

use super::rtkit::{Outcome, RtKitBus, request};
use crate::RtKitFailure;

const SERVICE: &str = "org.freedesktop.RealtimeKit1";
const PATH: &str = "/org/freedesktop/RealtimeKit1";
/// How long one call may take. The first may have to start the service.
const CALL_TIMEOUT: Duration = Duration::from_secs(2);

/// Asks rtkit to promote thread `tid` of this process, and waits for the answer.
///
/// The conversation runs on a thread of its own: `zbus::block_on` panics on a thread that is
/// already running zbus's runtime, and the caller may be one.
pub(super) fn promote(tid: u64, priority: i32) -> Outcome {
    std::thread::Builder::new()
        .name("syrp-rtkit".to_owned())
        .spawn(move || match SystemBus::connect() {
            Ok(mut bus) => request(&mut bus, tid, priority),
            Err(why) => Outcome::Refused(why),
        })
        .ok()
        .and_then(|asking| asking.join().ok())
        .unwrap_or(Outcome::Refused(RtKitFailure::Failed))
}

struct SystemBus(Connection);

impl SystemBus {
    fn connect() -> Result<Self, RtKitFailure> {
        let builder = connection::Builder::system().method_timeout(CALL_TIMEOUT);
        match zbus::block_on(builder.build()) {
            Ok(connection) => Ok(Self(connection)),
            Err(e) => Err(failure(&e)),
        }
    }

    fn call<B>(
        &self,
        interface: &str,
        method: &str,
        body: &B,
    ) -> Result<zbus::Message, RtKitFailure>
    where
        B: serde::ser::Serialize + zbus::DynamicType,
    {
        let call = self
            .0
            .call_method(Some(SERVICE), PATH, Some(interface), method, body);
        zbus::block_on(call).map_err(|e| failure(&e))
    }

    fn property<T: TryFrom<OwnedVariant>>(&self, name: &str) -> Result<T, RtKitFailure> {
        let reply = self.call("org.freedesktop.DBus.Properties", "Get", &(SERVICE, name))?;
        let value: OwnedVariant = reply.body().deserialize().map_err(|e| failure(&e))?;
        T::try_from(value).map_err(|_| RtKitFailure::Failed)
    }
}

/// Sorts a D-Bus error into the reasons callers can act on.
fn failure(e: &zbus::Error) -> RtKitFailure {
    match e {
        // Standard errors arrive as `FDO`, all others by name.
        zbus::Error::FDO(standard) => match &**standard {
            fdo::Error::ZBus(inner) => failure(inner),
            other => named_failure(other.name().as_str()),
        },
        zbus::Error::MethodError(name, ..) => named_failure(name.as_str()),
        zbus::Error::InputOutput(io) if io.kind() == ErrorKind::TimedOut => RtKitFailure::NoAnswer,
        // No socket at the bus's address, or nobody listening.
        zbus::Error::Connection(..) => RtKitFailure::Unavailable,
        _ => RtKitFailure::Failed,
    }
}

fn named_failure(name: &str) -> RtKitFailure {
    match name.strip_prefix("org.freedesktop.DBus.Error.") {
        Some("ServiceUnknown" | "NameHasNoOwner") => RtKitFailure::Unavailable,
        // The bus could not start the service.
        Some(n) if n.starts_with("Spawn.") => RtKitFailure::Unavailable,
        Some("AccessDenied") => RtKitFailure::Denied,
        Some("NoReply" | "Timeout" | "TimedOut") => RtKitFailure::NoAnswer,
        _ => RtKitFailure::Failed,
    }
}

impl RtKitBus for SystemBus {
    fn max_realtime_priority(&mut self) -> Result<i32, RtKitFailure> {
        self.property("MaxRealtimePriority")
    }

    fn rttime_usec_max(&mut self) -> Result<i64, RtKitFailure> {
        self.property("RTTimeUSecMax")
    }

    fn min_nice_level(&mut self) -> Result<i32, RtKitFailure> {
        self.property("MinNiceLevel")
    }

    fn limit_rttime(&mut self, usec: u64) -> Result<(), RtKitFailure> {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: `limit` is a valid, aligned, writable rlimit that outlives the call.
        if unsafe { libc::getrlimit(libc::RLIMIT_RTTIME, &mut limit) } != 0 {
            return Err(RtKitFailure::LimitRefused);
        }
        let usec = libc::rlim_t::try_from(usec).unwrap_or(libc::RLIM_INFINITY);
        // rtkit checks the hard limit too, so both go down; the hard one cannot go up again.
        // RLIM_INFINITY is the largest value, so `min` also replaces "no limit".
        limit.rlim_cur = limit.rlim_cur.min(usec);
        limit.rlim_max = limit.rlim_max.min(usec);
        // SAFETY: `limit` is a valid, initialised rlimit that outlives the call.
        match unsafe { libc::setrlimit(libc::RLIMIT_RTTIME, &limit) } {
            0 => Ok(()),
            _ => Err(RtKitFailure::LimitRefused),
        }
    }

    fn make_thread_realtime(&mut self, tid: u64, priority: u32) -> Result<(), RtKitFailure> {
        self.call(SERVICE, "MakeThreadRealtime", &(tid, priority))
            .map(drop)
    }

    fn make_thread_high_priority(&mut self, tid: u64, nice: i32) -> Result<(), RtKitFailure> {
        self.call(SERVICE, "MakeThreadHighPriority", &(tid, nice))
            .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::*;

    #[test]
    fn b4_dbus_errors_sort_into_reasons() {
        let standard = |e| failure(&zbus::Error::FDO(Box::new(e)));
        let text = String::new;
        let denied = standard(fdo::Error::AccessDenied(text()));
        assert_eq!(denied, RtKitFailure::Denied);
        let unknown = standard(fdo::Error::ServiceUnknown(text()));
        assert_eq!(unknown, RtKitFailure::Unavailable);
        assert_eq!(
            standard(fdo::Error::NoReply(text())),
            RtKitFailure::NoAnswer
        );
        assert_eq!(standard(fdo::Error::Failed(text())), RtKitFailure::Failed);
        let late = io::Error::from(ErrorKind::TimedOut);
        assert_eq!(failure(&late.into()), RtKitFailure::NoAnswer);
        let spawn = "org.freedesktop.DBus.Error.Spawn.ChildExited";
        assert_eq!(named_failure(spawn), RtKitFailure::Unavailable);
        assert_eq!(named_failure("com.example.Odd"), RtKitFailure::Failed);
    }
}
