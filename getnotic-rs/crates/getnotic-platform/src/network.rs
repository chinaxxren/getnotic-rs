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

/// Local network-path identity. Reading it does not send network traffic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PathSnapshot {
    pub online: Option<bool>,
    #[cfg(target_os = "macos")]
    pub revision: u64,
    #[cfg(not(target_os = "macos"))]
    pub routes: [Option<std::net::IpAddr>; 2],
}

pub fn path_snapshot() -> PathSnapshot {
    #[cfg(target_os = "macos")]
    {
        let (online, revision) = crate::macos_bridge::network_path();
        PathSnapshot { online, revision }
    }
    #[cfg(not(target_os = "macos"))]
    {
        // UDP connect selects a source address in the kernel without sending a packet.
        let routes =
            [("0.0.0.0:0", "192.0.2.1:9"), ("[::]:0", "[2001:db8::1]:9")].map(|(bind, target)| {
                let socket = std::net::UdpSocket::bind(bind).ok()?;
                socket.connect(target).ok()?;
                Some(socket.local_addr().ok()?.ip())
            });
        PathSnapshot {
            online: is_online(),
            routes,
        }
    }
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
