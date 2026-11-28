// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// Spec: keel.TYP-5
#![deny(unsafe_code)]

fn main() {
    wallstreet_lib::run()
}
