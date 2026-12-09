#!/usr/bin/env python3
"""Cohere Transcribe 2 (MLX) local engine: 16 kHz wav -> segments JSON.

Runs inside the dedicated venv that has mlx-audio (see README). The audio never
leaves this Mac; only the model weights are fetched once into the HF cache.
Output: {"segments": [{"start", "end", "text", "words": [{"text", "start"}]}]}.
"""
import argparse
import json
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--model', required=True)
    parser.add_argument('--audio', type=Path, required=True)
    parser.add_argument('--language', default='ko')
    parser.add_argument('--mode', choices=['clean', 'verbatim'], default='clean')
    parser.add_argument('--out', type=Path, required=True)
    args = parser.parse_args()

    from mlx_audio.stt import load  # imported late so --help works without the venv

    model = load(args.model)
    result = model.generate(str(args.audio), language=args.language,
                            transcript_mode=args.mode, word_timestamps=True)
    segments = [{'start': s.get('start'), 'end': s.get('end'), 'text': s.get('text'),
                 'words': [{'text': w.get('text', w.get('word')), 'start': w.get('start')}
                           for w in s.get('words') or []]}
                for s in result.segments or []]
    args.out.write_text(json.dumps({'segments': segments}, ensure_ascii=False), encoding='utf-8')


if __name__ == '__main__':
    main()
