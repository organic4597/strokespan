fn main() {
    println!("cargo:rerun-if-changed=src/video");
    println!("cargo:rerun-if-changed=src/broker.cpp");
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("macos") => {
            cc::Build::new()
                .file("src/video/macos_vt.m")
                .flag("-fobjc-arc")
                .flag("-fblocks")
                .compile("ssvideo");
            for name in [
                "Foundation",
                "CoreMedia",
                "CoreVideo",
                "CoreGraphics",
                "VideoToolbox",
            ] {
                println!("cargo:rustc-link-lib=framework={name}");
            }
            println!("cargo:rustc-link-arg=-Wl,-weak_framework,ScreenCaptureKit");
        }
        Ok("windows") => {
            cc::Build::new()
                .cpp(true)
                .flag_if_supported("/std:c++17")
                .flag_if_supported("/EHsc")
                .file("src/video/windows_mf.cpp")
                .file("src/broker.cpp")
                .compile("ssvideo");
            for name in [
                "d3d11",
                "advapi32",
                "dxgi",
                "mfplat",
                "mfuuid",
                "ole32",
                "oleaut32",
                "strmiids",
                "wmcodecdspuuid",
            ] {
                println!("cargo:rustc-link-lib={name}");
            }
        }
        _ => {}
    }
}
