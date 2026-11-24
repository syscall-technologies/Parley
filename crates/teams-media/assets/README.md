# teams-media assets

- `selfie_segmenter_landscape.bin`: MediaPipe's **selfie segmenter (landscape, 256×144)**,
  © Google LLC, Apache License 2.0
  (https://storage.googleapis.com/mediapipe-models/image_segmenter/selfie_segmenter_landscape/float16/latest/selfie_segmenter_landscape.tflite,
  model card: https://storage.googleapis.com/mediapipe-assets/Model%20Card%20MediaPipe%20Selfie%20Segmentation.pdf).
  Converted without changes to the weights (f16 kept) by `tools/segmodel/tflite2onnx.py` then
  `tools/segmodel/export.py` into the format `src/segment.rs` reads.
- `segment_fixture.txt`: onnxruntime's logits for `segment::tests::pattern()`, every 7th value
  (`export.py --fixture`), the reference for `segment::tests::matches_onnxruntime`.
