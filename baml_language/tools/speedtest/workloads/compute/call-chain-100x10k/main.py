exec("".join(f"def f{i}(n):\n    return f{i + 1}(n + 1)\n" for i in range(99)))

def f99(n):
    return n

def main():
    s = 0
    for _ in range(10000):
        s += f0(0)
    return s
