// Embeds the icon and version info into mintify.exe (Explorer > Properties > Details).
fn main() {
    println!("cargo:rerun-if-changed=assets/mintify.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        static_vcruntime::metabuild();
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/mintify.ico");
        res.set("ProductName", "Mintify");
        res.set("FileDescription", "Mintify");
        res.set("CompanyName", "mikey.wav");
        res.set(
            "LegalCopyright",
            "(c) 2026 mikey.wav. Not affiliated with Spotify. Spotify is a trademark of Spotify AB.",
        );
        if let Err(e) = res.compile() {
            println!("cargo:warning=couldn't embed icon/version info: {e}");
        }
    }
}
