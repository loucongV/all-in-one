//! Embeds the Windows application icon and PE version metadata on native Windows builds.
//!
//! Deliberately avoids embedding an application manifest because `gpui` (with its
//! `windows-manifest` feature enabled by `gpui_platform`) already embeds one.
//! Gated on the host OS (`cfg(target_os = "windows")`) so official Windows CI releases embed PE
//! resources cleanly while Linux-hosted cross-compilation dev builds do not require `rc.exe`.

fn main() {
    println!("cargo:rerun-if-changed=assets/icons/aio.ico");

    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icons/aio.ico");
        res.set("ProductName", "All-in-One");
        res.set(
            "FileDescription",
            "All-in-One — Agent, Code, Terminal, SSH & Database Workbench",
        );
        res.set("CompanyName", "All-in-One");
        if let Err(err) = res.compile() {
            panic!("failed to compile Windows icon/version resource: {err}");
        }
    }
}
