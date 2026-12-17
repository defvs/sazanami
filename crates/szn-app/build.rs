#![allow(clippy::disallowed_methods, reason = "never runs on a phone: plain files on the host")]

use cxx_qt_build::{CxxQtBuilder, QmlFile, QmlModule};

/// QML files that are singletons.
const SINGLETONS: &[&str] = &["Theme.qml", "App.qml", "Nav.qml", "Fmt.qml", "Player.qml"];

fn main() {
    // Every QML file in qml/ is part of the module (compiled into the binary's resources).
    let mut files: Vec<String> = std::fs::read_dir("qml")
        .expect("the qml folder")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".qml"))
        .collect();
    files.sort();
    println!("cargo::rerun-if-changed=qml");
    println!("cargo::rerun-if-changed=res");
    let qml: Vec<QmlFile> =
        files.iter().map(|n| QmlFile::from(format!("qml/{n}")).singleton(SINGLETONS.contains(&n.as_str()))).collect();
    CxxQtBuilder::new_qml_module(QmlModule::new("net.sazanami.app").qml_files(qml))
        .qt_module("Quick")
        .qt_module("QuickControls2")
        .files([
            "src/backend.rs",
            "src/images.rs",
            "src/model.rs",
            "src/audio_qml.rs",
            "src/transfers.rs",
            "src/rows.rs",
        ])
        .cpp_file("cpp/helpers.cpp")
        .qrc("res/app.qrc")
        .build();
}
