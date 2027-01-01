use std::collections::HashMap;
fn main(){
    let mut m: HashMap<String,i64> = HashMap::new();
    for i in 0..500000i64 { m.insert(format!("key{}",i), i); }
    let mut s: i64 = 0;
    for i in 0..500000i64 { s += m[&format!("key{}",i)]; }
    println!("{}", s);
}
