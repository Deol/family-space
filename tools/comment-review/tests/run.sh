#!/bin/sh
set -eu

cd "$(dirname "$0")/.."
mkdir -p .build
swiftc -O -framework Vision -framework ImageIO -framework CoreGraphics \
  OCR.swift -o .build/comment-review-ocr
python3 -m unittest discover -s tests -v