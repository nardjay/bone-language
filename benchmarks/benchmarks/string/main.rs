fn main(){
    let parts: Vec<&str> = vec!["bone"; 200000];
    let s = parts.join("-");
    println!("{}", s.len());
}
