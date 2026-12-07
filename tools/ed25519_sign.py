"""Ed25519 signing (RFC 8032, section 6) without third-party packages.

Only for synthetic test keys in the update rehearsal: it is not constant time and must never
hold a real signing key.
"""

import hashlib

P = 2**255 - 19
Q = 2**252 + 27742317777372353535851937790883648493


def _inv(value):
    return pow(value, P - 2, P)


D = -121665 * _inv(121666) % P
SQRT_M1 = pow(2, (P - 1) // 4, P)


def _add(a, b):
    c1 = (a[1] - a[0]) * (b[1] - b[0]) % P
    c2 = (a[1] + a[0]) * (b[1] + b[0]) % P
    c3 = 2 * a[3] * b[3] * D % P
    c4 = 2 * a[2] * b[2] % P
    e, f, g, h = c2 - c1, c4 - c3, c4 + c3, c2 + c1
    return (e * f % P, g * h % P, f * g % P, e * h % P)


def _mul(scalar, point):
    result = (0, 1, 1, 0)
    while scalar > 0:
        if scalar & 1:
            result = _add(result, point)
        point = _add(point, point)
        scalar >>= 1
    return result


def _compress(point):
    zinv = _inv(point[2])
    x, y = point[0] * zinv % P, point[1] * zinv % P
    return (y | ((x & 1) << 255)).to_bytes(32, "little")


def _base_point():
    y = 4 * _inv(5) % P
    x2 = (y * y - 1) * _inv(D * y * y + 1) % P
    x = pow(x2, (P + 3) // 8, P)
    if (x * x - x2) % P:
        x = x * SQRT_M1 % P
    if x & 1:
        x = P - x
    return (x, y, 1, x * y % P)


BASE = _base_point()


def _expand(seed):
    digest = hashlib.sha512(seed).digest()
    scalar = int.from_bytes(digest[:32], "little")
    scalar &= (1 << 254) - 8
    scalar |= 1 << 254
    return scalar, digest[32:]


def _hash_scalar(data):
    return int.from_bytes(hashlib.sha512(data).digest(), "little") % Q


def public_key(seed):
    scalar, _ = _expand(seed)
    return _compress(_mul(scalar, BASE))


def sign(seed, message):
    scalar, prefix = _expand(seed)
    public = _compress(_mul(scalar, BASE))
    r = _hash_scalar(prefix + message)
    point = _compress(_mul(r, BASE))
    s = (r + _hash_scalar(point + public + message) * scalar) % Q
    return point + s.to_bytes(32, "little")
