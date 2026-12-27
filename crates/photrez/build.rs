//! Build script for locale rebuild tracking and Windows PE icon/version resources.

#[path = "src/app/win_resource.rs"]
mod win_resource;

const WINDOWS_MANIFEST_XML: &[u8] = br#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
    <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
        <security>
            <requestedPrivileges>
                <requestedExecutionLevel level="asInvoker" uiAccess="false" />
            </requestedPrivileges>
        </security>
    </trustInfo>
    <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
        <application>
            <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}" />
        </application>
    </compatibility>
    <application xmlns="urn:schemas-microsoft-com:asm.v3">
        <windowsSettings>
            <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
            <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
            <heapType xmlns="http://schemas.microsoft.com/SMI/2020/WindowsSettings">SegmentHeap</heapType>
        </windowsSettings>
    </application>
    <dependency>
        <dependentAssembly>
            <assemblyIdentity
                type='win32'
                name='Microsoft.Windows.Common-Controls'
                version='6.0.0.0'
                processorArchitecture='*'
                publicKeyToken='6595b64144ccf1df'
            />
        </dependentAssembly>
    </dependency>
</assembly>
"#;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=locales");
    println!("cargo:rerun-if-changed=assets/icons/icon.ico");
    println!("cargo:rerun-if-env-changed=CARGO_ENCODED_RUSTFLAGS");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_resources()?;
    }
    Ok(())
}

fn embed_windows_resources() -> Result<(), Box<dyn std::error::Error>> {
    let manifest_dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR")?);
    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR")?);
    let icon_path = manifest_dir.join("assets/icons/icon.ico");
    let icon_bytes = std::fs::read(&icon_path)?;
    let entries = win_resource::parse_ico(&icon_bytes)?;
    let package_version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_owned());
    let version_info = win_resource::build_version_info(&win_resource::VersionMetadata {
        package_version: &package_version,
        product_name: "Photrez",
        file_description: "Photrez - Native Desktop Image Editor",
        original_filename: "photrez.exe",
        internal_name: "photrez",
        legal_copyright: "Copyright (c) Photrez contributors (AGPL-3.0-or-later)",
    });

    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let rustflags = std::env::var("CARGO_ENCODED_RUSTFLAGS").unwrap_or_default();
    let gnu_mold = target_env != "msvc" && rustflags.contains("fuse-ld=mold");

    if target_env == "msvc" || gnu_mold {
        // GNU mold drops COFF .rsrc from libgpui.a when a .res file is present, so include the manifest.
        let manifest = gnu_mold.then_some(WINDOWS_MANIFEST_XML);
        let res_bytes = win_resource::build_res_file(&entries, Some(&version_info), manifest);
        let res_path = out_dir.join("photrez-icon.res");
        std::fs::write(&res_path, res_bytes)?;
        println!("cargo:rustc-link-arg-bin=photrez={}", res_path.display());
    } else {
        let target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
        let arch = match target_arch.as_str() {
            "x86" => win_resource::CoffArch::X86,
            "aarch64" => win_resource::CoffArch::Aarch64,
            _ => win_resource::CoffArch::X86_64,
        };
        let obj_bytes = win_resource::build_coff_rsrc_object(&entries, Some(&version_info), arch);
        let obj_path = out_dir.join("photrez-icon.o");
        std::fs::write(&obj_path, obj_bytes)?;
        println!("cargo:rustc-link-arg-bin=photrez={}", obj_path.display());
    }
    Ok(())
}
