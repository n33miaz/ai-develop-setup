//! Which devices the owner enrolled as workers, and which were revoked (ADR 0038).
//!
//! The registry is rebuilt from the `worker/registry` stream. [`WorkerRegistry::apply`] is the
//! one rule for both uses: the replay, and the check of an event before it is appended. The
//! caller pairs the device and has the owner confirm it first.

use std::{collections::HashMap, num::NonZeroUsize};

use ads_contracts::{
    CommonActorV1, CommonIdV1, CommonTimestampV1, EventEnvelopeV1, EventWorkerEnrolledV1,
    EventWorkerEnrolledV1DataSigningKey, EventWorkerEnrolledV1Type, EventWorkerRevokedV1,
    EventWorkerRevokedV1Type,
};

use crate::{device::check_owner_device, worker::Worker};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnrollmentRefusal {
    /// The type is not one of the worker event versions this core reads.
    UnknownType,
    /// The envelope breaks the contract of its type.
    Invalid,
    /// The `seq` is not the next one of the stream.
    SeqGap,
    /// The actor is not a device of the owner named, or is a worker.
    NotOwnerDevice,
    /// The device was enrolled before, even if revoked since, or has another role.
    DeviceInUse,
    /// Another device was enrolled with this key, even if revoked since.
    KeyInUse,
    /// No worker of this owner has this id.
    UnknownWorker,
    AlreadyRevoked,
}

/// Every worker ever enrolled, over all owners. A revoked one stays, so that neither its id nor
/// its key is enrolled again.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct WorkerRegistry {
    workers: Vec<Worker>,
    keys: HashMap<CommonIdV1, EventWorkerEnrolledV1DataSigningKey>,
    head: u64,
}

impl WorkerRegistry {
    /// Rebuilds the registry from the whole stream, from `seq` 1. One event that does not hold
    /// refuses the stream: skipping it could hide a revocation. `owner_at` reads the registry of
    /// the owner's own devices at the instant of each event, as in the queue replay.
    pub fn replay<'a>(
        log: impl IntoIterator<Item = &'a EventEnvelopeV1>,
        owner_at: impl Fn(&CommonIdV1, &CommonTimestampV1) -> Option<CommonIdV1>,
    ) -> Result<Self, EnrollmentRefusal> {
        let mut registry = Self::default();
        for event in log {
            registry.apply(event, &owner_at)?;
        }
        Ok(registry)
    }

    /// Takes the next event of the stream. A refusal leaves the registry as it was.
    pub fn apply(
        &mut self,
        event: &EventEnvelopeV1,
        owner_at: impl Fn(&CommonIdV1, &CommonTimestampV1) -> Option<CommonIdV1>,
    ) -> Result<(), EnrollmentRefusal> {
        if event.seq.get() != self.head + 1 {
            return Err(EnrollmentRefusal::SeqGap);
        }
        match event.r#type.as_str() {
            EventWorkerEnrolledV1Type::VALUE => {
                let event: EventWorkerEnrolledV1 = typed(event)?;
                self.check_actor(&event.actor, &event.ts, &event.data.owner_id, &owner_at)?;
                // One role per device: a device the owner already acts from is not a worker.
                if owner_at(&event.data.device_id, &event.ts).is_some() {
                    return Err(EnrollmentRefusal::DeviceInUse);
                }
                self.enroll(event)?;
            }
            EventWorkerRevokedV1Type::VALUE => {
                let event: EventWorkerRevokedV1 = typed(event)?;
                self.check_actor(&event.actor, &event.ts, &event.data.owner_id, owner_at)?;
                self.revoke(&event.data.device_id, &event.data.owner_id)?;
            }
            _ => return Err(EnrollmentRefusal::UnknownType),
        }
        self.head += 1;
        Ok(())
    }

    /// What [`crate::worker::MainState`] decides on.
    pub fn workers(&self) -> &[Worker] {
        &self.workers
    }

    /// The `seq` of the last event taken; 0 for an empty stream.
    pub fn head(&self) -> u64 {
        self.head
    }

    /// The key that verifies the commands of `device`; `None` once revoked.
    pub fn signing_key(&self, device: &CommonIdV1) -> Option<&EventWorkerEnrolledV1DataSigningKey> {
        let worker = self.workers.iter().find(|w| w.device_id == *device)?;
        (!worker.revoked).then(|| self.keys.get(device)).flatten()
    }

    fn check_actor(
        &self,
        actor: &CommonActorV1,
        at: &CommonTimestampV1,
        owner: &CommonIdV1,
        owner_at: impl Fn(&CommonIdV1, &CommonTimestampV1) -> Option<CommonIdV1>,
    ) -> Result<(), EnrollmentRefusal> {
        if self.keys.contains_key(&actor.id) {
            return Err(EnrollmentRefusal::NotOwnerDevice);
        }
        check_owner_device(actor, at, owner, owner_at)
            .map_err(|_| EnrollmentRefusal::NotOwnerDevice)
    }

    fn enroll(&mut self, event: EventWorkerEnrolledV1) -> Result<(), EnrollmentRefusal> {
        let data = event.into_fields().data;
        if self.keys.contains_key(&data.device_id) {
            return Err(EnrollmentRefusal::DeviceInUse);
        }
        if self.keys.values().any(|key| *key == data.signing_key) {
            return Err(EnrollmentRefusal::KeyInUse);
        }
        self.keys.insert(data.device_id.clone(), data.signing_key);
        self.workers.push(Worker {
            device_id: data.device_id,
            owner_id: data.owner_id,
            revoked: false,
            queues: data.queues.into_vec(),
            workspace_aliases: data.workspace_aliases.into_vec(),
            tools: data.tools.into_vec(),
            max_leases: data
                .max_leases
                .and_then(|max| NonZeroUsize::new(max.get().into())),
        });
        Ok(())
    }

    fn revoke(&mut self, device: &CommonIdV1, owner: &CommonIdV1) -> Result<(), EnrollmentRefusal> {
        let worker = self
            .workers
            .iter_mut()
            .find(|worker| worker.device_id == *device && worker.owner_id == *owner)
            .ok_or(EnrollmentRefusal::UnknownWorker)?;
        if worker.revoked {
            return Err(EnrollmentRefusal::AlreadyRevoked);
        }
        worker.revoked = true;
        Ok(())
    }
}

fn typed<T: serde::de::DeserializeOwned>(event: &EventEnvelopeV1) -> Result<T, EnrollmentRefusal> {
    serde_json::to_value(event)
        .and_then(serde_json::from_value)
        .map_err(|_| EnrollmentRefusal::Invalid)
}
