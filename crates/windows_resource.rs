// Shared by the build scripts of the app and the command line (`include!`d):
// puts the icon and the version details into the Windows .exe.

fn embed_windows_resource(description: &str, exe: &str) {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    println!("cargo:rerun-if-changed=../windows_resource.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap().replace('\\', "/");
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let mut n = version.split(['.', '-']).map(|p| p.parse::<u16>().unwrap_or(0)).chain(std::iter::repeat(0));
    let (a, b, c) = (n.next().unwrap(), n.next().unwrap(), n.next().unwrap());
    let rc = format!(
        r#"1 ICON "{dir}/../../assets/icon.ico"
1 VERSIONINFO
FILEVERSION {a},{b},{c},0
PRODUCTVERSION {a},{b},{c},0
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "CroatianApoxyomenos"
      VALUE "FileDescription", "{description}"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "{exe}"
      VALUE "LegalCopyright", "Copyright (c) 2026 CroatianApoxyomenos. MIT License."
      VALUE "OriginalFilename", "{exe}"
      VALUE "ProductName", "SizeCraft"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    let path = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("app.rc");
    std::fs::write(&path, rc).unwrap();
    embed_resource::compile(&path, embed_resource::NONE).manifest_optional().unwrap();
}
