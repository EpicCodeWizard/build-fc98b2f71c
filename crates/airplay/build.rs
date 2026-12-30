// playfair (GPL-3.0, from UxPlay) and a thin layer over the AAC decoder in capture's libavcodec.
use std::path::PathBuf;

fn main() {
    let here = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let pf = "third_party/playfair";
    println!("cargo:rerun-if-changed={pf}");
    println!("cargo:rerun-if-changed=src/aacshim.c");
    println!("cargo:rerun-if-env-changed=IPHONE_MCP_FFMPEG_DIR");
    cc::Build::new()
        .files(["playfair.c", "omg_hax.c", "modified_md5.c", "sap_hash.c", "hand_garble.c"].map(|f| format!("{pf}/{f}")))
        .include(pf)
        .warnings(false)
        .opt_level(2)
        .compile("playfair");
    // the library itself is linked by `capture`
    let ff = std::env::var_os("IPHONE_MCP_FFMPEG_DIR").map(PathBuf::from).unwrap_or_else(|| here.join("../capture/third_party/ffmpeg-build"));
    cc::Build::new().file("src/aacshim.c").include(ff.join("include")).warnings(false).opt_level(2).compile("aacshim");
}
