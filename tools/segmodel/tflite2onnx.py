"""Converts MediaPipe's selfie segmenter (landscape, 144x256, Apache-2.0) from TFLite to ONNX,
the step before export.py (TFLite tools cannot read its custom `Convolution2DTransposeBias`). Dev-time only:
    python -m venv venv && venv/bin/pip install tflite onnx numpy
    venv/bin/python tflite2onnx.py selfie_segmenter_landscape.tflite out.onnx
The graph is rewritten NHWC -> NCHW: input [1,3,144,256] RGB in 0..1, output [1,1,144,256]
person probability. Covers only the ops this model uses."""
import struct, sys
import numpy as np, onnx, tflite
from onnx import helper, numpy_helper, TensorProto

src, dst = sys.argv[1], sys.argv[2]
buf = open(src, 'rb').read()
m = tflite.Model.GetRootAsModel(buf, 0)
g = m.Subgraphs(0)
OPS = {v: k for k, v in tflite.BuiltinOperator.__dict__.items() if not k.startswith('_')}
DT = {tflite.TensorType.FLOAT32: np.float32, tflite.TensorType.FLOAT16: np.float16, tflite.TensorType.INT32: np.int32}

def tensor(i): return g.Tensors(i)
def name(i): return f't{i}'
def shape(i): return [int(x) for x in tensor(i).ShapeAsNumpy()]
consts = {}  # tensor index -> numpy array (NHWC layout as in the file)
def const(i):
    if i in consts: return consts[i]
    t = tensor(i); b = m.Buffers(t.Buffer())
    if b.DataLength() == 0: return None
    a = np.frombuffer(b.DataAsNumpy().tobytes(), dtype=DT[t.Type()]).reshape(shape(i))
    consts[i] = a
    return a

nodes, inits = [], []
def init(nm, a): inits.append(numpy_helper.from_array(np.ascontiguousarray(a), nm)); return nm
def act(out, fused):
    if fused == 0: return out
    assert fused == 1, f'activation {fused}'
    nodes.append(helper.make_node('Relu', [out + '_pre'], [out])); return out + '_pre'
def nchw_const(a, nm):
    # Elementwise operands: 4-D NHWC -> NCHW, 1-D per-channel -> [C,1,1].
    a = a.astype(np.float32)
    if a.ndim == 4: a = a.transpose(0, 3, 1, 2)
    elif a.ndim == 1 and a.size > 1: a = a.reshape(-1, 1, 1)
    return init(nm, a)
def same_pads(i_shape, k, s, padding):
    if padding != tflite.Padding.SAME: return [0, 0, 0, 0]
    pads = []
    for n, kk, ss in zip(i_shape, k, s):
        out = -(-n // ss); total = max((out - 1) * ss + kk - n, 0); pads.append((total // 2, total - total // 2))
    return [pads[0][0], pads[1][0], pads[0][1], pads[1][1]]

for k in range(g.OperatorsLength()):
    op = g.Operators(k); oc = m.OperatorCodes(op.OpcodeIndex())
    code = max(oc.BuiltinCode(), oc.DeprecatedBuiltinCode())
    kind = OPS.get(code) if code != 32 else oc.CustomCode().decode()
    ins = [op.Inputs(j) for j in range(op.InputsLength())]
    out = op.Outputs(0); o = name(out)
    def inp(j):
        i = ins[j]
        if const(i) is not None and not any(x.name == name(i) for x in inits): nchw_const(const(i), name(i))
        return name(i)
    opt = op.BuiltinOptions()
    if kind == 'DEQUANTIZE':
        consts[out] = const(ins[0]).astype(np.float32)
    elif kind in ('CONV_2D', 'DEPTHWISE_CONV_2D'):
        o_ = tflite.Conv2DOptions() if kind == 'CONV_2D' else tflite.DepthwiseConv2DOptions()
        o_.Init(opt.Bytes, opt.Pos)
        w = const(ins[1]).astype(np.float32)
        kh, kw = w.shape[1], w.shape[2]
        if kind == 'CONV_2D': W, group = w.transpose(0, 3, 1, 2), 1
        else: W, group = w.transpose(3, 0, 1, 2), shape(ins[0])[3]
        s = [o_.StrideH(), o_.StrideW()]
        args = [name(ins[0]), init(o + '_w', W)]
        if len(ins) > 2 and ins[2] >= 0: args.append(init(o + '_b', const(ins[2]).astype(np.float32)))
        nodes.append(helper.make_node('Conv', args, [act(o, o_.FusedActivationFunction())], kernel_shape=[kh, kw], strides=s, group=group, pads=same_pads(shape(ins[0])[1:3], [kh, kw], s, o_.Padding())))
    elif kind == 'Convolution2DTransposeBias':
        # Custom options: TfLiteTransposeConvParams {padding, stride_w, stride_h}.
        padding, sw, sh = struct.unpack('<iii', bytes(op.CustomOptionsAsNumpy())[:12])
        w = const(ins[1]).astype(np.float32)  # [O, KH, KW, I]
        oh, ow = shape(out)[1:3]
        assert padding == 1 and w.shape[1] == sh and w.shape[2] == sw, 'only kernel == stride, SAME'
        nodes.append(helper.make_node('ConvTranspose', [name(ins[0]), init(o + '_w', w.transpose(3, 0, 1, 2)), init(o + '_b', const(ins[2]).astype(np.float32))], [o], kernel_shape=[w.shape[1], w.shape[2]], strides=[sh, sw], output_shape=[oh, ow]))
    elif kind in ('ADD', 'MUL'):
        o_ = tflite.AddOptions() if kind == 'ADD' else tflite.MulOptions(); o_.Init(opt.Bytes, opt.Pos)
        nodes.append(helper.make_node(kind.title(), [inp(0), inp(1)], [act(o, o_.FusedActivationFunction())]))
    elif kind in ('RELU', 'HARD_SWISH', 'LOGISTIC'):
        nodes.append(helper.make_node({'RELU': 'Relu', 'HARD_SWISH': 'HardSwish', 'LOGISTIC': 'Sigmoid'}[kind], [inp(0)], [o]))
    elif kind == 'MEAN':
        axes = [{1: 2, 2: 3, 3: 1}[int(a)] for a in const(ins[1]).ravel()]
        o_ = tflite.ReducerOptions(); o_.Init(opt.Bytes, opt.Pos)
        assert o_.KeepDims()
        nodes.append(helper.make_node('ReduceMean', [inp(0)], [o], axes=axes, keepdims=1))
    elif kind == 'RESIZE_BILINEAR':
        o_ = tflite.ResizeBilinearOptions(); o_.Init(opt.Bytes, opt.Pos)
        n, h, w_, c = shape(out)
        mode = 'half_pixel' if o_.HalfPixelCenters() else 'align_corners' if o_.AlignCorners() else 'asymmetric'
        sizes = init(o + '_sizes', np.array([n, c, h, w_], dtype=np.int64))
        nodes.append(helper.make_node('Resize', [name(ins[0]), '', '', sizes], [o], mode='linear', coordinate_transformation_mode=mode))
    else:
        raise SystemExit(f'unsupported op {kind}')

i_in, i_out = g.Inputs(0), g.Outputs(0)
_, h, w, c = shape(i_in)
graph = helper.make_graph(nodes, 'selfie_segmenter_landscape',
    [helper.make_tensor_value_info(name(i_in), TensorProto.FLOAT, [1, c, h, w])],
    [helper.make_tensor_value_info(name(i_out), TensorProto.FLOAT, [1, shape(i_out)[3], h, w])], inits)
model = helper.make_model(graph, opset_imports=[helper.make_opsetid('', 14)], producer_name='parley tflite2onnx')
model.ir_version = 7
onnx.checker.check_model(model)
onnx.save(model, dst)
print(f'{len(nodes)} nodes, {sum(a.size for a in consts.values() if a.dtype == np.float32)} weights -> {dst}')
