fn main() {
    #[cfg(target_os = "windows")]
    {
        println!("cargo:rerun-if-changed=../../assets/drydock.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/drydock.ico");
        res.set("ProductName", "Drydock Launcher");
        res.set("FileDescription", "Drydock Application & Unity Launcher");
        res.set("OriginalFilename", "drydock.exe");
        if let Err(err) = res.compile() {
            panic!("failed to compile Windows icon resource: {err}");
        }
    }
}
