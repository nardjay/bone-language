package main
import "fmt"
func main(){
    m := make(map[string]int64)
    for i:=int64(0);i<500000;i++ { m[fmt.Sprintf("key%d",i)] = i }
    var s int64
    for i:=int64(0);i<500000;i++ { s += m[fmt.Sprintf("key%d",i)] }
    fmt.Println(s)
}
