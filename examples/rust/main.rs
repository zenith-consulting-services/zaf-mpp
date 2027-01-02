//! Part of zaf-mpp (LGPL-2.1-or-later). Reads a schedule with the crate
//! itself. A Rust program does not need batches or JSON: it gets the project.
//!
//!     cargo run --release --example rust -- schedule.xer

use std::error::Error;

fn main() -> Result<(), Box<dyn Error>> {
    let path = std::env::args().nth(1).ok_or("usage: rust SCHEDULE")?;
    let project = zaf_mpp::read_project_bytes(&std::fs::read(path)?)?;

    let title = project.properties.title.as_deref().unwrap_or("(no name)");
    println!("Project: {title}");
    for task in project.tasks.iter().take(5) {
        let name = task.name.as_deref().unwrap_or("(no name)");
        println!("{}: {name}", task.id);
    }
    println!("Tasks: {}", project.tasks.len());
    Ok(())
}
