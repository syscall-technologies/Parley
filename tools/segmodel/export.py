"""Writes the ONNX from tflite2onnx.py as Parley's own segmenter format (teams_media::segment),
run by our small CPU runtime instead of an inference library. Dev-time only:
    venv/bin/python export.py selfie.onnx crates/teams-media/assets/selfie_segmenter_landscape.bin
With --fixture <file>, also writes the test fixture: onnxruntime's logits (before the final
sigmoid) for segment::tests::pattern(), every 7th value (needs `pip install onnxruntime`).

Format, little-endian: b"PSEG", u32 version 1, u32 tensors, u32 ops, u32 input, u32 output;
per tensor u32 c, h, w; per op u32 kind then its fields; weights as IEEE f16 (the model's own
precision), each array preceded by its u32 length."""
import struct, sys
import numpy as np, onnx
from onnx import numpy_helper, shape_inference

src, dst = sys.argv[1], sys.argv[2]
m = shape_inference.infer_shapes(onnx.load(src))
g = m.graph
init = {i.name: numpy_helper.to_array(i) for i in g.initializer}
dims = {v.name: [d.dim_value for d in v.type.tensor_type.shape.dim] for v in list(g.value_info) + list(g.input) + list(g.output)}
ids = {}
def tid(name):
    if name not in ids: ids[name] = len(ids)
    return ids[name]
tid(g.input[0].name)
ops, head = bytearray(), bytearray()
buf = ops
def u32(*v): buf.extend(struct.pack(f'<{len(v)}I', *v))
def f16(a):
    a = np.ascontiguousarray(a, dtype=np.float16).ravel()
    u32(a.size); buf.extend(a.tobytes())
def attr(n, k, d=None):
    for a in n.attribute:
        if a.name == k: return onnx.helper.get_attribute_value(a)
    return d
KIND = {'Conv': 0, 'ConvTranspose': 1, 'Add': 2, 'Mul': 3, 'Relu': 4, 'HardSwish': 5, 'Sigmoid': 6, 'ReduceMean': 7, 'Resize': 8}
for n in g.node:
    u32(KIND[n.op_type])
    if n.op_type == 'Conv':
        w, b = init[n.input[1]], init[n.input[2]]
        p = attr(n, 'pads')  # top, left, bottom, right
        u32(tid(n.input[0]), w.shape[2], attr(n, 'strides')[0], attr(n, 'group', 1), p[0], p[1]); f16(w); f16(b)
    elif n.op_type == 'ConvTranspose':
        w, b = init[n.input[1]], init[n.input[2]]
        assert w.shape[2] == attr(n, 'strides')[0] == 2
        u32(tid(n.input[0])); f16(w); f16(b)
    elif n.op_type in ('Add', 'Mul'):
        u32(tid(n.input[0]), tid(n.input[1]))
    elif n.op_type == 'ReduceMean':
        assert sorted(attr(n, 'axes')) == [2, 3]
        u32(tid(n.input[0]))
    elif n.op_type == 'Resize':
        assert attr(n, 'coordinate_transformation_mode').decode() == 'half_pixel'
        u32(tid(n.input[0]))
    else:
        u32(tid(n.input[0]))
    u32(tid(n.output[0]))
names = sorted(ids, key=ids.get)
buf = head
u32(len(names), len(g.node), ids[g.input[0].name], ids[g.output[0].name])
for nm in names:
    _, c, h, w = dims[nm]
    u32(c, h, w)
open(dst, 'wb').write(b'PSEG' + struct.pack('<I', 1) + bytes(head) + bytes(ops))
print(f'{len(names)} tensors, {len(g.node)} ops -> {dst} ({len(head) + len(ops) + 8} bytes)')

if '--fixture' in sys.argv:
    import onnxruntime as ort
    logits = g.node[-1].input[0]
    assert g.node[-1].op_type == 'Sigmoid'
    g.output.append(onnx.helper.make_tensor_value_info(logits, onnx.TensorProto.FLOAT, dims[logits]))
    s = ort.InferenceSession(m.SerializeToString())
    # Same as segment::tests::pattern(): a bright oval "head and shoulders" on a dark wall.
    c, h, w = 3, 144, 256
    y, x = np.mgrid[0:h, 0:w].astype(np.float32)
    head = ((x - 128) / 34) ** 2 + ((y - 58) / 42) ** 2 < 1
    body = ((x - 128) / 90) ** 2 + ((y - 160) / 62) ** 2 < 1
    img = np.where(head | body, 0.8, 0.15)[None].repeat(3, 0) + 0.05 * np.sin(x * 0.3 + y * 0.2)[None] * np.array([1, 0.5, -1], np.float32)[:, None, None]
    lg = s.run([logits], {g.input[0].name: img[None].astype(np.float32)})[0].ravel()[::7]
    open(sys.argv[sys.argv.index('--fixture') + 1], 'w').write(' '.join(f'{v:.4f}' for v in lg))
    print('fixture', lg.size, 'values, sigmoid mean', (1 / (1 + np.exp(-lg))).mean())
