//! The window shared by the desktop binary and the mobile entry point.

use tauri::{App, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder, Wry};

const HTTP_ORIGIN: &str = "http://tauri.localhost";
const CUSTOM_ORIGIN: &str = "tauri://localhost";

/// Configuration and bundled interface, with the overrides of the target platform.
pub fn context() -> tauri::Context<Wry> {
    tauri::generate_context!()
}

/// Whether `url` belongs to the bundled interface. iOS has no `http` origin for local content.
pub fn is_window_url(url: &Url) -> bool {
    let origin = if cfg!(target_os = "ios") {
        CUSTOM_ORIGIN
    } else {
        HTTP_ORIGIN
    };
    is_origin(url, origin)
}

fn is_origin(url: &Url, expected: &str) -> bool {
    let origin = url.origin();
    if origin.is_tuple() {
        return origin.ascii_serialization() == expected;
    }
    // A custom scheme has an opaque origin, so its parts are compared.
    url.port().is_none()
        && url
            .host_str()
            .is_some_and(|host| format!("{}://{host}", url.scheme()) == expected)
}

/// Opens the bundled interface; `size` is ignored where the window fills the screen.
pub fn open_window(app: &App, size: Option<(f64, f64)>) -> tauri::Result<WebviewWindow> {
    let mut config = app.config().app.windows[0].clone();
    if let Some((width, height)) = size {
        config.width = width;
        config.height = height;
    }
    config.url = WebviewUrl::App("index.html".into());
    WebviewWindowBuilder::from_config(app, &config)?
        .on_navigation(is_window_url)
        .build()
}

/// Opens the interface alone: no tray, inherited input or local connection on a phone.
#[cfg(mobile)]
#[tauri::mobile_entry_point]
fn run() {
    tauri::Builder::default()
        .setup(|app| {
            open_window(app, None)?;
            Ok(())
        })
        .run(context())
        .expect("mobile startup failed");
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn config(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn only_the_bundled_interface_is_a_window_url() {
        for (url, http, custom) in [
            ("http://tauri.localhost/index.html", true, false),
            ("tauri://localhost/index.html", false, true),
            ("https://tauri.localhost/", false, false),
            ("http://tauri.localhost:8080/", false, false),
            ("http://tauri.localhost.example/", false, false),
            ("tauri://example/", false, false),
            ("tauri://localhost:8080/", false, false),
            ("https://example.com/", false, false),
            ("about:blank", false, false),
        ] {
            let url = url.parse().unwrap();
            assert_eq!(is_origin(&url, HTTP_ORIGIN), http, "{url}");
            assert_eq!(is_origin(&url, CUSTOM_ORIGIN), custom, "{url}");
        }
    }

    /// Without `window.__TAURI__` the interface opens with its sample data: a phone has no core.
    #[test]
    fn only_phones_hide_the_desktop_bridge_from_the_interface() {
        let desktop = config(include_str!("../tauri.conf.json"));
        assert_eq!(desktop["app"]["withGlobalTauri"], true);
        for phone in [
            include_str!("../tauri.android.conf.json"),
            include_str!("../tauri.ios.conf.json"),
        ] {
            assert_eq!(
                config(phone)["app"],
                serde_json::json!({"withGlobalTauri": false})
            );
        }
    }
}
