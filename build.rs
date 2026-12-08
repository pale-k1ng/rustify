fn main() {
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("res/secret-icon.ico");
        res.set("ProductName", "rustify");
        res.set(
            "FileDescription",
            "Rust host for the Spotify XPUI web-player bundle",
        );
        res.compile().expect("failed to compile Windows resources");
    }
}
