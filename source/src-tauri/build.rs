use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=ISLAND_UPDATE_ENDPOINT");
    println!("cargo:rerun-if-env-changed=ISLAND_UPDATE_PUBLIC_KEY");
    println!("cargo:rerun-if-changed=wv2/WebView2Loader.dll");
    println!("cargo:rerun-if-changed=icons/icon.ico");
    println!("cargo:rerun-if-changed=icons/32x32.png");
    println!("cargo:rerun-if-changed=icons/128x128.png");
    println!("cargo:rerun-if-changed=icons/128x128@2x.png");

    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
        println!("cargo:rustc-link-search=native={}", out_dir.display());
        let c_path = out_dir.join("wv2_imp.c");
        let o_path = out_dir.join("wv2_imp.o");
        let c_src = r#"
extern void CompareBrowserVersions(void);
extern void CreateCoreWebView2Environment(void);
extern void CreateCoreWebView2EnvironmentWithOptions(void);
extern void GetAvailableCoreWebView2BrowserVersionString(void);
extern void GetAvailableCoreWebView2BrowserVersionStringWithOptions(void);

const void *__imp_CompareBrowserVersions = (const void *)&CompareBrowserVersions;
const void *__imp_CreateCoreWebView2Environment = (const void *)&CreateCoreWebView2Environment;
const void *__imp_CreateCoreWebView2EnvironmentWithOptions = (const void *)&CreateCoreWebView2EnvironmentWithOptions;
const void *__imp_GetAvailableCoreWebView2BrowserVersionString = (const void *)&GetAvailableCoreWebView2BrowserVersionString;
const void *__imp_GetAvailableCoreWebView2BrowserVersionStringWithOptions = (const void *)&GetAvailableCoreWebView2BrowserVersionStringWithOptions;
"#;
        fs::write(&c_path, c_src).expect("write wv2_imp.c");
        let status = Command::new("gcc")
            .args(["-c", c_path.to_str().unwrap(), "-o", o_path.to_str().unwrap()])
            .status()
            .expect("invoke gcc for wv2_imp.o");
        assert!(status.success(), "gcc failed compiling wv2_imp.o");
        println!("cargo:rustc-link-arg={}", o_path.display());
    }

    tauri_build::build()
}
