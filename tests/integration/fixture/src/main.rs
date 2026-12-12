fn main() {
    let mut greeting = helper::greeting().to_string();
    if cfg!(feature = "a") {
        greeting.push_str("+a");
    }
    if cfg!(feature = "b") {
        greeting.push_str("+b");
    }
    println!("{greeting}");
}
