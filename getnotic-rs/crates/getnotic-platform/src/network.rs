//! Whether this computer has a network connection, from each system's own
//! API: `NWPathMonitor` on macOS, `INetworkListManager` on Windows and
//! NetworkManager's `Connectivity` property on Linux.
//!
//! `None` means the system could not say (no NetworkManager, the monitor has
//! not reported yet); callers then try the request and let it fail.

/// `Some(true)` online, `Some(false)` offline, `None` unknown.
pub fn is_online() -> Option<bool> {
    imp::is_online()
}

/// True unless the system says it is offline.
pub fn maybe_online() -> bool {
    is_online() != Some(false)
}

#[cfg(target_os = "macos")]
mod imp {
    pub fn is_online() -> Option<bool> {
        crate::macos_bridge::network_status()
    }
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Networking::NetworkListManager::{
        INetworkListManager, NLM_CONNECTIVITY_IPV4_INTERNET, NLM_CONNECTIVITY_IPV6_INTERNET,
        NetworkListManager,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };

    pub fn is_online() -> Option<bool> {
        // Each call initializes COM for its own thread, so it is safe from
        // any thread the engine uses.
        unsafe {
            let initialized = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            let result = (|| {
                let manager: INetworkListManager =
                    CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL).ok()?;
                let connectivity = manager.GetConnectivity().ok()?;
                let internet = NLM_CONNECTIVITY_IPV4_INTERNET.0 | NLM_CONNECTIVITY_IPV6_INTERNET.0;
                Some(connectivity.0 & internet != 0)
            })();
            if initialized {
                CoUninitialize();
            }
            result
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::time::Duration;

    /// NetworkManager's `NMConnectivityState`: 1 none, 2 portal, 3 limited,
    /// 4 full; 0 unknown.
    pub fn is_online() -> Option<bool> {
        let connection = zbus::blocking::connection::Builder::system()
            .ok()?
            .method_timeout(Duration::from_secs(2))
            .build()
            .ok()?;
        let proxy = zbus::blocking::Proxy::new(
            &connection,
            "org.freedesktop.NetworkManager",
            "/org/freedesktop/NetworkManager",
            "org.freedesktop.NetworkManager",
        )
        .ok()?;
        let state: u32 = proxy.get_property("Connectivity").ok()?;
        match state {
            0 => None,
            1 => Some(false),
            _ => Some(true),
        }
    }
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
mod imp {
    pub fn is_online() -> Option<bool> {
        None
    }
}
