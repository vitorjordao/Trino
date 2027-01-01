# What a person saw wrong in the lamplighter (thin fingers, a nose like a column,
# a lock floating before the fringe), as numbers of the built meshes.
#
#   blender --background --factory-startup --python tools/blender/test_lamplighter_shape.py
import os

_HERE = os.path.dirname(os.path.abspath(__file__))
__file__ = os.path.join(_HERE, "lamplighter.py")
exec(open(__file__, encoding="utf-8").read().split('if __name__ == "__main__"')[0], globals())


def nose_columns(b, t):
    """Across the row of the nose's tip: how wide its flat ridge is, and how wide
    the nose is at its wings (the mesh's first two columns on each side)."""
    z = t["landmarks"]["nose_tip"][2]
    co, faces, reg, _ = _read(b)
    row = {i for f, r in zip(faces, reg) if r == "face" for i in f if abs(co[i][2] - z) < 0.006 and co[i][0] > 0}
    return [2 * x for x in sorted(co[i][0] for i in row)[:2]]


def finger(b, name="middle_l"):
    """A finger's width in the middle over its length."""
    co, faces, reg, _ = _read(b)
    P = np.array([co[i] for i in sorted({i for f, r in zip(faces, reg) if r == name for i in f})])
    d = P - P.mean(0)
    w, v = np.linalg.eigh(d.T @ d)
    along = d @ v[:, 2]
    mid = P[np.abs(along) < np.ptp(along) * 0.3]
    return float(np.ptp(mid @ _unit(np.array([0.0, 1.0, 0.0]))) / np.ptp(along))


def main():
    for o in list(bpy.data.objects):
        bpy.data.objects.remove(o)
    t = table()
    b = body(t, "full")
    ridge, wings = nose_columns(b, t)
    print(f"SHAPE nose: ridge {ridge * 1000:.1f} mm, wings {wings * 1000:.1f} mm")
    assert ridge <= 0.012, f"the nose's tip is a flat {ridge * 1000:.1f} mm wide"
    assert 0.022 <= wings <= 0.032, f"the nose is {wings * 1000:.1f} mm wide at its wings"
    f = finger(b)
    print(f"SHAPE middle finger: width over length {f:.3f}")
    assert 0.28 <= f <= 0.40, f"the middle finger is {f:.3f} of its length wide (0.21: a finger too long and thin)"
    # The low fringe is two wide locks: their own thickness reaches 3.5 cm.
    for tier, style, most in (("full", HAIR_STYLE, 0.11), ("low", HAIR_LOW, 0.14)):
        got = hair_check(hair(b, t, style, tier), b, t, views=6, stand_off=most)
        print(f"SHAPE hair {tier}: {got['numbers']}")
        assert not [x for x in got["findings"] if "floats" in x], got["findings"]
    # Planted: the lock as it was, four centimetres before the fringe.
    bad = {**HAIR_STYLE, "loose": [{"root": (8, 82), "through": [(0.10, 0.36, 0.45), (0.21, 0.47, 0.31), (0.26, 0.46, 0.13)], "width": 0.13}]}
    got = hair_check(hair(b, t, bad, "full"), b, t, views=6, stand_off=0.11)
    assert [x for x in got["findings"] if "floats" in x], f"the floating lock was not heard: {got['numbers']}"
    print("LAMPLIGHTER_SHAPE_PASS")


main()
