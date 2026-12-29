fn main() {
    slint_build::compile("ui/window.slint").expect("failed to compile the window");
    println!("cargo:rerun-if-changed=assets/moment.ico");
    winres::WindowsResource::new()
        .set_icon("assets/moment.ico")
        .set("FileDescription", "moment.")
        .set("ProductName", "moment.")
        .set("InternalName", "moment")
        .set("OriginalFilename", "moment.exe")
        .compile()
        .expect("failed to add the icon and version");
}
