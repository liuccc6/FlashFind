fn main() {
    println!("cargo:rerun-if-changed=assets/flashfind.ico");
    println!("cargo:rerun-if-changed=assets/wechat_contact.jpg");
    println!("cargo:rerun-if-changed=assets/wechat_reward.jpg");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon_with_id("assets/flashfind.ico", "1");
        res.set("ProductName", "闪搜 FlashFind");
        res.set("FileDescription", "闪搜 FlashFind — 极速纯离线本地文件搜索工具");
        res.set("LegalCopyright", "Copyright (c) 2026 liuccc6 (MIT License)");
        res.set("OriginalFilename", "FlashFind.exe");
        if let Err(e) = res.compile() {
            println!("cargo:warning=winresource compile skipped: {e}");
        }
    }
}
