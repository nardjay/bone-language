m = {}
for i in range(500000):
    m[f"key{i}"] = i
s = 0
for i in range(500000):
    s += m[f"key{i}"]
print(s)
