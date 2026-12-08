import hashlib
import json
import struct
import sys

# SHA-256 over all row-major RGBA bytes and, separately, little-endian u32 ids.
EXPECTED = [
    ('12fa18db009289a51cd86abd718886387e958b6c3189703a3b54e8e4ce2e25fb', '79aa1b1e2c4cb64792c785f03ee230b3d2e34dfc0cd29612ccf5ac3b86a1fd7a'),
    ('8fffd5064bd40ee3bc6fd47680cdc7f0a5286870bc4b2384f4ae5fc6f8d4fff0', 'c7d2fbff2cba80691ecf156cbb1fb166aa368c068f6d2edb5f0842cc96a318c8'),
    ('67a897af2829e76d5ef11484c47c254990308bb6cd1463bc63f70d92d4e1ead3', '8e7641b69813c25cfa522411680506872ce00dc6f31c6597998195a02bd9d941'),
    ('aea2e87315c199ff3b42032f3254cd18b2b5e0b05e0005a876e9c0ea59ac36e4', '667daa20c9dca2cd5eb6c390eea4f52c8dc7c9ff6a5bf1f5fe0ff5613f712da4'),
    ('6845f87ba5781f9eded29d469ffcf4e7f8c1a9c8c94c76c26955519c169f6f6d', '5ad98c51a664d2c5a2ae4a02972945084bc32b0189d411b4c0ece08024a853e6'),
    ('6845f87ba5781f9eded29d469ffcf4e7f8c1a9c8c94c76c26955519c169f6f6d', '5ad98c51a664d2c5a2ae4a02972945084bc32b0189d411b4c0ece08024a853e6'),
    ('36e99c3356e0c0868f7c79ac0fe06ec7575c490e78aa432db4110cc709a1fe77', '7ddb04b968a35f13a4954e3e79bce3ba91de2be750665d2042ee0433357d1638'),
]
SAMPLES = [
    [(0, 0, 0), (32, 32, 2), (20, 20, 1), (40, 40, 1)],
    [(0, 0, 0), (32, 32, 14), (25, 32, 13)],
    [(0, 0, 0), (32, 32, 30), (40, 40, 30)],
    [(25, 32, 41), (32, 32, 40), (40, 40, 40)],
    [(32, 31, 50), (20, 20, 51), (32, 32, 50)],
    [(32, 31, 50), (20, 20, 51), (32, 32, 50)],
    [(11, 32, 60), (32, 32, 61), (52, 32, 62)],
]
scene, rgba_source, ids_source, output = sys.argv[1:]
scene = int(scene)
with open(rgba_source) as f:
    rgba = bytes.fromhex(json.load(f)['result']['value']['hex'])
with open(ids_source) as f:
    ids = json.load(f)['result']['value']
assert len(rgba) == 64 * 64 * 4 and len(ids) == 64 * 64
actual = (hashlib.sha256(rgba).hexdigest(), hashlib.sha256(b''.join(struct.pack('<I', i) for i in ids)).hexdigest())
assert actual == EXPECTED[scene], f'scene {scene}: {actual} != {EXPECTED[scene]}'
for x, y, expected in SAMPLES[scene]:
    assert ids[y * 64 + x] == expected, (scene, x, y, ids[y * 64 + x], expected)
if scene == 2:
    assert 31 in ids and 32 not in ids and 33 not in ids
    colors = {rgba[4*i:4*i+3] for i, pixel_id in enumerate(ids) if pixel_id == 31}
    assert len(colors) > 1, 'Gouraud triangle must vary in brightness'
if scene == 6:
    for x, rgb in [(11, bytes([229, 102, 38])), (32, bytes([114, 51, 19])), (52, bytes([0, 0, 0]))]:
        i = 4 * (32 * 64 + x)
        assert rgba[i:i + 3] == rgb, (x, rgba[i:i + 3], rgb)
with open(output, 'wb') as f:
    f.write(rgba)
