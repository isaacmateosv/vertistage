# syntax=docker/dockerfile:1.7
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# VertiStage model forge: exports person detectors to ONNX and writes models-manifest.json
# (SHA-256 per file) for the desktop app and `vertistage-cli models fetch`.
#
#   docker build -t vertistage-model-forge docker/model-forge
#   docker run --rm -v "$PWD/out:/out" vertistage-model-forge
#   docker run --rm -v "$PWD/out:/out" vertistage-model-forge --models yolo11s@640 \
#       --base-url https://github.com/isaacmateosv/vertistage/releases/download/models-v1
#
# Ultralytics YOLO weights are AGPL-3.0: check the licence before distributing exported models.

FROM python:3.12-slim-trixie

ENV PIP_NO_CACHE_DIR=1 \
    PIP_DISABLE_PIP_VERSION_CHECK=1 \
    PYTHONDONTWRITEBYTECODE=1 \
    PYTHONUNBUFFERED=1 \
    # Never let Ultralytics pip-install packages at runtime: the toolchain is pinned below.
    YOLO_AUTOINSTALL=false \
    YOLO_CONFIG_DIR=/tmp/ultralytics

RUN apt-get update \
    && apt-get install -y --no-install-recommends libgl1 libglib2.0-0 \
    && rm -rf /var/lib/apt/lists/*

RUN pip install --index-url https://download.pytorch.org/whl/cpu torch==2.15.0 torchvision==0.29.2

COPY requirements.txt /forge/requirements.txt
RUN pip install -r /forge/requirements.txt

COPY export_models.py LICENSE /forge/

RUN useradd --create-home --uid 10001 forge && mkdir -p /out && chown forge /out
USER forge
WORKDIR /home/forge

ENTRYPOINT ["python", "/forge/export_models.py"]
CMD ["--models", "yolo11n,yolo11s,yolo11n@320", "--out", "/out"]
