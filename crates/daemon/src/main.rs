//! Inicialização do daemon local.

mod recover;

use ads_contracts::daemon_exit::HOST_UNAVAILABLE;
use ads_core::vault::Vault;
use ads_daemon::api::{ApiError, InboxFile, LocalApi};
use ads_daemon::pairing::PairingRequest;
use ads_daemon::pty_client::{ClientConfig, ClientError, PtyClient};
use ads_daemon::startup::{InstanceLock, attach_product_controls, load_config};
use ads_daemon::tool_launcher::ToolLauncher;
use std::process::ExitCode;
use std::sync::Arc;

fn print_launch_url(url: &mut String, out: &mut impl std::io::Write) -> std::io::Result<()> {
    use zeroize::Zeroize;
    let result = writeln!(out, "{url}").and_then(|()| out.flush());
    url.zeroize();
    result
}

/// Shows what the user must read first, then announces on `out` that the daemon is ready.
fn announce<T, E: Into<Box<dyn std::error::Error>>>(
    desktop: bool,
    line: &mut String,
    show: impl FnOnce() -> Result<T, E>,
    out: &mut impl std::io::Write,
) -> Result<T, Box<dyn std::error::Error>> {
    let shown = show().map_err(Into::into)?;
    let printed = print_launch_url(line, out);
    // A closed or unavailable window must not interrupt the daemon.
    if !desktop {
        printed.map_err(|_| ApiError::Unavailable)?;
    }
    Ok(shown)
}

#[cfg_attr(
    test,
    allow(dead_code, reason = "the integration target calls run directly")
)]
fn main() -> ExitCode {
    run(ads_adapter_vault::OsVault)
}

#[tokio::main(flavor = "current_thread")]
pub(crate) async fn run(vault: impl Vault + Send + Sync + 'static) -> ExitCode {
    let result: Result<(), Box<dyn std::error::Error>> = async {
        // The daemon runs as a common user: an elevated session would leave its files owned
        // by the Administrators group.
        ads_daemon::audit::check_session()?;
        let mut args = std::env::args_os().skip(1).peekable();
        let instance_lock = if args.next_if(|arg| arg == "--instance-lock").is_some() {
            let path = args.next().ok_or("missing daemon instance lock path")?;
            Some(InstanceLock::acquire(std::path::Path::new(&path))?)
        } else {
            None
        };
        let recovery = recover::Request::take(&mut args)?;
        let desktop = args.next_if(|arg| arg == "--desktop").is_some();
        let without_storage = args.next_if(|arg| arg == "--without-storage").is_some();
        let pairing = PairingRequest::take(&mut args)?;
        if let Some(request) = &pairing {
            request.check_output(&std::io::stderr())?;
        }
        let args = args.map(|arg| arg.into_string().map_err(|_| "invalid daemon argument"));
        let (config, host_config, tools, storage, api_adapter, organize) =
            load_config(args.collect::<Result<Vec<_>, _>>()?.into_iter())?;
        let vault = Arc::new(vault);
        // Held for the whole run; `usage.get` reads its spend guard.
        let api_calls = ads_daemon::api_calls::ApiCalls::over_network(
            api_adapter,
            vault.clone(),
            time::OffsetDateTime::now_utc(),
        )
        .map_err(|_| "the clock gives a date the api adapter cannot record")?
        .map(Arc::new);
        let config = if desktop {
            config.for_desktop()
        } else {
            config
        };
        let mut launcher = ToolLauncher::from_process_env(
            &tools,
            ads_core::tool_launch::HostRules::host(),
            ads_adapter_claude::DiskProbe,
            ads_adapter_codex::DiskProbe,
        )?;
        if let Some(request) = recovery {
            let workdirs = launcher.check_workdirs(|warning| eprintln!("{warning}"));
            return Ok(recover::run(
                &request,
                &ads_daemon::audit::vault_directory()?,
                &storage?,
                vault,
                &workdirs,
                &mut std::io::stdout(),
            )?);
        }
        let host = tokio::time::timeout(
            std::time::Duration::from_millis(config.host_timeout_ms),
            PtyClient::connect(&host_config, ClientConfig::recommended(&host_config)),
        )
        .await
        .map_err(|_| ClientError::Transport)??;
        let workdirs = launcher.check_workdirs(|warning| eprintln!("{warning}"));
        let organize = organize.with_profiles(launcher.profile_dirs());
        let max_list_bytes = config.approval_list_max_bytes;
        let pairing_seconds = config.pairing_code_seconds;
        let inbox = InboxFile::from_config(&config, std::env::home_dir().as_deref());
        let api = LocalApi::bind(config, host, Arc::new(launcher)).await?;
        let api = api.with_usage(ads_daemon::api_calls::startup_usage(&tools, api_calls));
        let api = match inbox {
            Some(file) => api.with_inbox(Arc::new(file)),
            None => api,
        };
        // A readiness check must not migrate the user's database nor start queued tasks.
        let api = if without_storage {
            api
        } else {
            attach_product_controls(
                api,
                storage,
                vault,
                instance_lock.as_ref(),
                &workdirs,
                max_list_bytes,
                &organize,
            )
        };
        let mut line = zeroize::Zeroizing::new(if desktop {
            api.desktop_bootstrap()?
        } else {
            api.launch_url()?
        });
        // Held for the whole run: the code is valid only while this value exists. Standard
        // output carries only the launch line.
        let _pairing = announce(
            desktop,
            &mut line,
            || {
                pairing
                    .map(|request| request.show(pairing_seconds, &mut std::io::stderr()))
                    .transpose()
            },
            &mut std::io::stdout(),
        )?;
        Ok(api.run().await?)
    }
    .await;
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ads-daemon: {error}");
            // Only the connection to the host fails with a `ClientError`.
            match error.downcast_ref() {
                Some(ClientError::Transport | ClientError::Disconnected) => HOST_UNAVAILABLE.into(),
                _ => ExitCode::FAILURE,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn printed_url_is_one_line_and_erased_even_when_output_fails() {
        use super::print_launch_url;
        let original = "http://localhost:5173/#core=ws://127.0.0.1:1234&token=credential-sentinel";
        let mut url = original.to_owned();
        let mut bytes = Vec::new();
        print_launch_url(&mut url, &mut bytes).unwrap();
        assert_eq!(bytes, format!("{original}\n").as_bytes());
        assert!(url.is_empty());
        struct Broken;
        impl std::io::Write for Broken {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut url = original.to_owned();
        assert!(print_launch_url(&mut url, &mut Broken).is_err());
        assert!(url.is_empty());
    }

    #[test]
    fn nothing_is_announced_when_the_pairing_code_cannot_be_shown() {
        use super::announce;
        use ads_daemon::pairing::PairingError;
        for desktop in [false, true] {
            let mut line = "launch line".to_owned();
            let mut out = Vec::new();
            let show = || Err::<(), _>(PairingError::Output);
            assert!(announce(desktop, &mut line, show, &mut out).is_err());
            assert!(out.is_empty(), "desktop: {desktop}");
        }
    }
}
