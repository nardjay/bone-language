fn main(){
    let mut v: Vec<i64> = Vec::with_capacity(1_000_000);
    let mut x: i64 = 12345;
    for _ in 0..1_000_000 { x = (x*1103515245 + 12345) % 2147483648; v.push(x % 1000000); }
    v.sort_unstable();
    println!("{} {} {}", v[0], v[500000], v[999999]);
}
