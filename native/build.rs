// SPDX-License-Identifier: GPL-2.0-or-later

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=convert2it.manifest");
    let mut resource = winresource::WindowsResource::new();
    resource.set_manifest(include_str!("convert2it.manifest"));
    resource
        .compile_for("convert2it")
        .expect("could not compile the Windows manifest resource");
}
