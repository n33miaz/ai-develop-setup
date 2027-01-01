use super::*;

#[test]
fn binding_lock_refuses_a_second_holder_until_release() {
    let directory = fixture();
    let first = lock_binding(&directory).unwrap();
    assert_eq!(lock_binding(&directory).unwrap_err(), StorageError::Busy);
    drop(first);
    assert!(lock_binding(&directory).is_ok());
}

// A child process being started holds a copy of the handle until it runs its program; the copy
// shares the lock, so closing the original must not be enough.
#[test]
fn a_dropped_lock_is_released_while_a_copy_of_its_handle_lives() {
    let directory = fixture();
    for take in [take_binding, take_runtime] {
        let lock = take(&directory).unwrap();
        let copy = lock.0.try_clone().unwrap();
        drop(lock);
        let next = take(&directory);
        drop(copy);
        next.unwrap();
    }
}

// The runtime lock of a refused start belongs to the API that goes on without the controls.
#[tokio::test]
async fn a_refused_start_holds_the_runtime_lock_only_while_the_api_lives() {
    use crate::api::{ApiConfig, LocalApi};
    use crate::organize_startup::OrganizeConfig;
    use crate::pty_client::{ClientConfig, PtyClient};
    use crate::startup::attach_controls;
    use crate::tool_launcher::ToolLauncher;
    use ads_core::tool_launch::{DiskProbe, HostRules};
    use ads_ptyhost::{FakeBackend, HostConfig, PtyHost, server};
    use std::{cell::RefCell, rc::Rc};

    let fixture = LocalFixture::new();
    let directory = fixture.root.join("vault");
    let database = fixture.root.join("audit/audit.db");
    drop(fixture.open().unwrap());
    let before = fs::read(&database).unwrap();
    let (log, _) = fixture.open().unwrap();
    log.log().unwrap().append(&event(1)).unwrap();
    drop(log);
    fs::write(&database, before).unwrap();

    let host =
        Arc::new(PtyHost::new(Arc::new(FakeBackend::with_echo()), HostConfig::defaults()).unwrap());
    for served in [false, true] {
        let launcher = ToolLauncher::from_toml_str(
            "",
            HostRules::host(),
            std::iter::empty::<(&str, &str)>(),
            DiskProbe,
            DiskProbe,
        )
        .unwrap();
        let (near, far) = tokio::io::duplex(262_144);
        let peer = tokio::spawn(server::connection(host.clone(), far));
        let client = PtyClient::over(near, ClientConfig::recommended(host.config()))
            .await
            .unwrap();
        let config = ApiConfig::from_toml_str("").unwrap();
        let max_list_bytes = config.approval_list_max_bytes;
        let api = LocalApi::bind(config, client, Arc::new(launcher))
            .await
            .unwrap();
        // Takes the lock at the first moment it is free, as another process could.
        let taken = Rc::new(RefCell::new(None));
        let (slot, folder) = (taken.clone(), directory.clone());
        AFTER_RELEASE.set(Some(Box::new(move || {
            let mut slot = slot.borrow_mut();
            if slot.is_none() {
                *slot = take_runtime(&folder).ok();
            }
        })));
        let off = OrganizeConfig::from_toml_str("")
            .unwrap()
            .with_profiles(Vec::new());
        let api = attach_controls(api, &[], max_list_bytes, &off, |paths| {
            open_local_product_in(
                &directory,
                &fixture.storage,
                fixture.vault.clone(),
                None,
                paths,
            )
        });
        let held = || matches!(take_runtime(&directory), Err(LockError::Locked));
        assert!(taken.borrow().is_none(), "the lock was free in between");
        assert!(held(), "served: {served}");
        if served {
            let mut daemon = Box::pin(api.run());
            // One poll takes the API apart and leaves it serving.
            let polled = std::future::poll_fn(|cx| daemon.as_mut().poll(cx).is_pending().into());
            assert!(polled.await);
            assert!(taken.borrow().is_none(), "the lock was free in between");
            assert!(held(), "the lock ended before the service");
            AFTER_RELEASE.set(None);
        } else {
            AFTER_RELEASE.set(None);
            drop(api);
        }
        drop(take_runtime(&directory).unwrap());
        peer.abort();
        let _ = peer.await;
    }
}
