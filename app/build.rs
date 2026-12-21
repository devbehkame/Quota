//! Gives the Windows exe its icon and version details (GPUI adds the DPI-aware manifest).

fn main() {
    println!("cargo:rerun-if-changed=icons/icon.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon_with_id("icons/icon.ico", "1");
        res.set("ProductName", "Quota");
        res.set("FileDescription", "Quota");
        res.set("CompanyName", "Quota");
        res.compile().expect("embed the Windows resources");
    }
}
