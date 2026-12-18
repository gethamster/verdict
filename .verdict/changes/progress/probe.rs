// What std::thread::available_parallelism returns here, which is what
// `oss-verdict run` uses for its default number of jobs. Built and run in
// the container by header-in-container.sh, which only prints it.
fn main() {
    match std::thread::available_parallelism() {
        Ok(n) => println!("{n}"),
        Err(e) => println!("error: {e}"),
    }
}
