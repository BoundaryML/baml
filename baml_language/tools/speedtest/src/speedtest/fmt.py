

def fmt_ms(seconds):
    ms = seconds * 1000
    if ms >= 100:
        return f"{ms:.0f}ms"
    elif ms >= 10:
        return f"{ms:.1f}ms"
    elif ms >= 0.1:
        return f"{ms:.2f}ms"
    else:
        return f"{ms * 1000:.2f}µs"


def fmt_ratio(a, b):
    if b == 0:
        return "—"
    r = a / b
    if r >= 10:
        return f"{r:.0f}x"
    elif r >= 1:
        return f"{r:.1f}x"
    else:
        return f"{r:.2f}x"


def sig_marker(curr_med, curr_sd, base_med, base_sd):
    if not (curr_med and base_med and curr_med > 0 and base_med > 0):
        return False
    curr_cov = curr_sd / curr_med if curr_sd else 0.0
    base_cov = base_sd / base_med if base_sd else 0.0
    ratio = base_med / curr_med
    noise = 2.0 * ((curr_cov ** 2 + base_cov ** 2) ** 0.5)
    deviation = abs(ratio - 1.0)
    return deviation > noise
