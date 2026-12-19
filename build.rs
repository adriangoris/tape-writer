// Compiles data/resources.gresource.xml (icons, CSS) into the binary.
fn main() {
    glib_build_tools::compile_resources(
        &["data"],
        "data/resources.gresource.xml",
        "tape-writer.gresource",
    );
}
