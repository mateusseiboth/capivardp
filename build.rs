// Compiles the C bridge over libfreerdp (csrc/capi.c).
fn main() {
    println!("cargo:rerun-if-changed=csrc/capi.c");
    println!("cargo:rerun-if-changed=csrc/capi.h");

    let mut includes = Vec::new();
    for lib in ["freerdp-client3", "freerdp3", "winpr3"] {
        let l = pkg_config::Config::new()
            .atleast_version("3.10")
            .probe(lib)
            .unwrap_or_else(|e| panic!("{lib} não encontrado via pkg-config: {e}"));
        includes.extend(l.include_paths);
    }

    let mut build = cc::Build::new();
    build.file("csrc/capi.c").std("gnu11").warnings(true);
    build.flag_if_supported("-Wno-deprecated-declarations");
    build.flag_if_supported("-Wno-unused-parameter");
    for inc in includes {
        build.include(inc);
    }
    build.compile("capi");
}
