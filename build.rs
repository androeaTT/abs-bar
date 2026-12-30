fn main() {
    glib_build_tools::compile_resources(
        &["data"],
        "data/abs-bar.gresource.xml",
        "abs-bar.gresource",
    );
    pkg_config::Config::new()
        .atleast_version("1.0")
        .probe("libcava")
        .expect("libcava is required (Arch: pacman -S libcava)");
}
