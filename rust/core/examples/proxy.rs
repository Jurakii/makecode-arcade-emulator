//! Runs the proxy on its own, for testing it with a browser:
//!   cargo run -p arcade-core --example proxy -- <data folder> [upstream origin] [--offline]
//! Prints the port and the Chromium switches to use.
use arcade_core::{cache::RequestCache, proxy, store::Store};

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let data = args.first().cloned().unwrap_or_else(|| "proxy-data".into());
    let upstream = args.get(1).filter(|a| a.starts_with("http")).cloned();
    let offline = args.iter().any(|a| a == "--offline");
    let store = Store::open(&data).unwrap();
    let cache = RequestCache::new(store.dir().join("offline-cache")).unwrap();
    let handle = proxy::start(proxy::ProxyConfig { store, cache, offline, upstream }).await.unwrap();
    println!("PORT {}", handle.port);
    println!("SPKI {}", handle.spki_sha256);
    println!("ARGS {}", handle.browser_args());
    let mut rx = handle.events.subscribe();
    while let Ok(ev) = rx.recv().await {
        println!("EVENT {ev:?}");
    }
}
