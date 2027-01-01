package main
import ("fmt"; "strings")
func main(){
    parts := make([]string, 200000)
    for i := range parts { parts[i] = "bone" }
    s := strings.Join(parts, "-")
    fmt.Println(len(s))
}
