// What std::thread::available_parallelism returns here, which is what
// `oss-verdict run` uses for its default number of jobs. Built by linux.sh
// and run in each container by box.sh, which records it.
fn main() {
    match std::thread::available_parallelism() {
        Ok(n) => println!("{n}"),
        Err(e) => println!("error: {e}"),
    }
}
