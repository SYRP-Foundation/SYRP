// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Endpoint changes: what Windows reports, turned into the contract's `DeviceChange`s.
//!
//! Windows calls the backend's client on a thread of its own, where nothing may block. The
//! client only queues an [`EndpointEvent`]; the `syrp-wasapi-watch` thread does the rest.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel, sync_channel};
use std::thread::JoinHandle;

use syrp_device_api::{DeviceChange, DeviceChangeNotifier, DeviceId};

use crate::endpoint::{Backend, Flow};
use crate::{WasapiError, WasapiErrorKind};

/// What the system says about an endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EndpointEvent {
    /// A new endpoint, in a state the event does not tell.
    Appeared(DeviceId),
    /// The endpoint became active.
    Active(DeviceId),
    /// The endpoint is disabled, unplugged or removed.
    Gone(DeviceId),
    /// The console default render endpoint is another one, or none.
    DefaultRender,
}

enum Message {
    Event(EndpointEvent),
    End,
}

/// Takes events from any thread without blocking it.
#[derive(Clone)]
pub(crate) struct Listener(Sender<Message>);

impl Listener {
    pub(crate) fn tell(&self, event: EndpointEvent) {
        // Fails only while the watcher is ending, when nobody wants the event.
        let _ = self.0.send(Message::Event(event));
    }
}

/// The endpoints the notifier's owner knows to be active. Windows reports one plug or unplug
/// as several events; only the first changes this set.
struct Known {
    active: HashSet<DeviceId>,
    notifier: DeviceChangeNotifier,
}

impl Known {
    fn add(&mut self, id: DeviceId) {
        if self.active.insert(id.clone()) {
            self.notifier.notify(DeviceChange::Added(id));
        }
    }

    fn remove(&mut self, id: DeviceId) {
        if self.active.remove(&id) {
            self.notifier.notify(DeviceChange::Removed(id));
        }
    }

    /// Reports how `now` differs from what was known.
    fn update(&mut self, now: &HashSet<DeviceId>) {
        let gone: Vec<_> = self.active.difference(now).cloned().collect();
        gone.into_iter().for_each(|id| self.remove(id));
        now.iter().cloned().for_each(|id| self.add(id));
    }
}

fn active<B: Backend>(backend: &B) -> Result<HashSet<DeviceId>, WasapiError> {
    let mut all = backend.list(Flow::Render)?;
    all.extend(backend.list(Flow::Capture)?);
    Ok(all.iter().map(|info| info.id().clone()).collect())
}

/// Reports endpoint changes to a notifier until dropped.
pub(crate) struct Watcher {
    messages: Sender<Message>,
    thread: Option<JoinHandle<()>>,
}

impl Watcher {
    /// Returns once the system reports changes.
    pub(crate) fn start<B: Backend>(
        backend: Arc<B>,
        notifier: DeviceChangeNotifier,
    ) -> Result<Self, WasapiError> {
        const FAILED: WasapiError =
            WasapiError::new(WasapiErrorKind::ThreadFailed, "watching endpoints");
        let (messages, inbox) = channel();
        let (ready, started) = sync_channel(1);
        let listener = Listener(messages.clone());
        let run = move || {
            let setup = || {
                let attachment = backend.attach()?;
                // A system that cannot list its endpoints has shown nobody any.
                let mut known = Known {
                    active: active(&*backend).unwrap_or_default(),
                    notifier,
                };
                let registration = backend.watch(listener)?;
                // Whatever changed between the list and the registration raised no event.
                if let Ok(now) = active(&*backend) {
                    known.update(&now);
                }
                Ok((known, registration, attachment))
            };
            // The registration is dropped before the attachment, which has to outlive it.
            let (mut known, _registration, _attachment) = match setup() {
                Ok((known, registration, attachment)) => {
                    let _ = ready.send(Ok(()));
                    (known, registration, attachment)
                }
                Err(e) => {
                    let _ = ready.send(Err(e));
                    return;
                }
            };
            while let Ok(Message::Event(event)) = inbox.recv() {
                match event {
                    EndpointEvent::Active(id) => known.add(id),
                    EndpointEvent::Gone(id) => known.remove(id),
                    EndpointEvent::Appeared(id) => {
                        if active(&*backend).is_ok_and(|now| now.contains(&id)) {
                            known.add(id);
                        }
                    }
                    EndpointEvent::DefaultRender => {
                        known.notifier.notify(DeviceChange::DefaultChanged);
                    }
                }
            }
        };
        let thread = std::thread::Builder::new()
            .name("syrp-wasapi-watch".into())
            .spawn(run)
            .map_err(|_| FAILED)?;
        let watcher = Watcher {
            messages,
            thread: Some(thread),
        };
        started.recv().map_err(|_| FAILED)??;
        Ok(watcher)
    }
}

impl Drop for Watcher {
    /// Nothing is reported after this returns.
    fn drop(&mut self) {
        let _ = self.messages.send(Message::End);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(all(test, windows))]
pub(crate) mod testing {
    use super::*;

    /// A listener, and a closure that takes the events it got.
    pub(crate) fn recorder() -> (Listener, impl Fn() -> Vec<EndpointEvent>) {
        let (messages, inbox) = channel();
        let events = move || {
            let event = |m| match m {
                Message::Event(event) => Some(event),
                Message::End => None,
            };
            inbox.try_iter().filter_map(event).collect()
        };
        (Listener(messages), events)
    }
}
