Adapter: AMD Radeon Graphics (RADV RENOIR) (Vulkan)
1920x1080, 240 frames a row

| MSAA | Post | Air | composite GPU ms (median / p95) | shafts GPU ms (median / p95) | post GPU ms | scene GPU ms | frame off ms | frame on ms | Δ frame ms (median of pairs) |
|---|---|---|---|---|---|---|---|---|---|
| 4x | none | fog | 0.758 / 1.088 | - | - | 2.375 | 3.128 | 3.955 | +0.918 |
| 4x | none | fog + shafts | 0.817 / 1.014 | 0.602 / 0.723 | - | 2.192 | 3.265 | 5.031 | +1.797 |
| 4x | neutral | fog | 1.009 / 1.219 | - | 0.544 | 3.706 | 5.659 | 6.883 | +1.262 |
| 4x | neutral | fog + shafts | 1.141 / 1.666 | 0.647 / 0.918 | 0.587 | 4.115 | 5.002 | 7.165 | +2.065 |
| off | none | fog | 0.819 / 1.023 | - | - | 0.329 | 0.572 | 1.266 | +0.611 |
| off | none | fog + shafts | 0.891 / 1.154 | 0.477 / 0.559 | - | 0.326 | 0.618 | 2.504 | +1.885 |
