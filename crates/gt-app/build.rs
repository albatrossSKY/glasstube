fn main() {
    println!("cargo:rerun-if-changed=../../packaging/icons/glasstube.ico");

    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../packaging/icons/glasstube.ico");
        res.set("ProductName", "GlassTube");
        res.set(
            "FileDescription",
            "GlassTube — Pure-Rust YouTube Music Desktop Client",
        );
        if let Err(err) = res.compile() {
            println!("cargo:warning=could not embed Windows exe icon: {err}");
        }
    }
}
