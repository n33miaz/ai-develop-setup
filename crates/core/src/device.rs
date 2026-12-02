//! Whether an actor is a device of a given owner.

use ads_contracts::{CommonActorV1, CommonActorV1Kind, CommonIdV1, CommonTimestampV1};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeviceRefusal {
    NotDevice,
    NotOwnerDevice,
}

/// `owner_at` reads the device registry at the instant `at`; it is not asked about an agent or
/// the daemon.
pub(crate) fn check_owner_device(
    actor: &CommonActorV1,
    at: &CommonTimestampV1,
    owner: &CommonIdV1,
    owner_at: impl Fn(&CommonIdV1, &CommonTimestampV1) -> Option<CommonIdV1>,
) -> Result<(), DeviceRefusal> {
    if actor.kind != CommonActorV1Kind::Device {
        return Err(DeviceRefusal::NotDevice);
    }
    if owner_at(&actor.id, at).as_ref() != Some(owner) {
        return Err(DeviceRefusal::NotOwnerDevice);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{DeviceRefusal, check_owner_device};
    use ads_contracts::{CommonActorV1, CommonActorV1Kind, CommonIdV1, CommonTimestampV1};

    fn id(value: &str) -> CommonIdV1 {
        CommonIdV1::try_from(value.to_string()).expect("valid test id")
    }

    fn timestamp() -> CommonTimestampV1 {
        CommonTimestampV1::try_from("2026-01-01T00:00:00Z".to_string())
            .expect("valid test timestamp")
    }

    #[test]
    fn non_device_actor_is_refused_without_querying_registry() {
        let actor = CommonActorV1 {
            kind: CommonActorV1Kind::Daemon,
            id: id("daemon-1"),
        };
        let owner = id("owner-1");
        let result = check_owner_device(&actor, &timestamp(), &owner, |_, _| {
            panic!("owner_at must not be called for non-device actors")
        });
        assert_eq!(result, Err(DeviceRefusal::NotDevice));
    }

    #[test]
    fn device_ownership_checks_missing_other_and_matching_owner() {
        let actor = CommonActorV1 {
            kind: CommonActorV1Kind::Device,
            id: id("device-1"),
        };
        let owner = id("owner-1");
        let other = id("owner-2");
        let at = timestamp();

        assert_eq!(
            check_owner_device(&actor, &at, &owner, |_, _| None),
            Err(DeviceRefusal::NotOwnerDevice)
        );
        assert_eq!(
            check_owner_device(&actor, &at, &owner, |_, _| Some(other.clone())),
            Err(DeviceRefusal::NotOwnerDevice)
        );
        assert_eq!(
            check_owner_device(&actor, &at, &owner, |_, _| Some(owner.clone())),
            Ok(())
        );
    }
}
