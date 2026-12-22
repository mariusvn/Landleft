/// From the `VERSION` file at the root of the repository.
const VERSION: &str = include_str!("../../../VERSION").trim_ascii();

fn main() {
    println!("landleft {VERSION}");
}
