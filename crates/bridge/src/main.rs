//! `wl-bridge <port> <token>`: connects to the app that waits on this port of its own machine, and serves it until the
//! connection ends.

fn main() {
    #[cfg(any(windows, target_os = "linux"))]
    {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let port = args.first().and_then(|p| p.parse().ok());
        let (Some(port), Some(token)) = (port, args.get(1)) else {
            eprintln!("wl-bridge <port> <token>");
            std::process::exit(2);
        };
        if let Err(err) = wl_bridge::server::run(port, token) {
            eprintln!("wl-bridge: {err}");
            std::process::exit(1);
        }
    }
}
