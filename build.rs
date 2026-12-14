fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/novacam.ico");
        let mut res = winres::WindowsResource::new();
        res.set_icon("assets/novacam.ico");
        res.set("ProductName", "NovaCam Live");
        res.set("FileDescription", "NovaCam Live — Native Rust RTSP/NVR Camera Monitor");
        res.compile().expect("Failed to compile Windows icon resource");
    }
}
