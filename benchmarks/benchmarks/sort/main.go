package main
import ("fmt"; "slices")
func main(){
    v := make([]int64, 0, 1000000)
    var x int64 = 12345
    for i:=0;i<1000000;i++ { x=(x*1103515245+12345)%2147483648; v=append(v, x%1000000) }
    slices.Sort(v)
    fmt.Printf("%d %d %d\n", v[0], v[500000], v[999999])
}
