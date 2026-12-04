FROM ghcr.io/astral-sh/uv:0.13.13@sha256:9e1c389e8f3a953f5ae331d9ff0bc33740f897ac790c7333a3dc2326606b16fe AS uv

FROM docker.io/rocm/pytorch:rocm7.2.1_ubuntu24.04_py3.12_pytorch_release_2.9.1@sha256:96a2fb24dec9896e2f8238178f0c49d0dcc4c7dcc597be09e4564316bd86d191

ARG COMFYUI_TAG=v0.46.0
ARG COMFYUI_COMMIT=a277b5bf213e8a44fa34817b7770b54f86ef4cea

WORKDIR /opt/comfyui
RUN git clone --depth 1 --branch "${COMFYUI_TAG}" --single-branch \
        https://github.com/Comfy-Org/ComfyUI.git /opt/comfyui \
    && test "$(git -C /opt/comfyui rev-parse HEAD)" = "${COMFYUI_COMMIT}" \
    && rm -rf /opt/comfyui/.git

COPY requirements.lock /tmp/requirements.lock
RUN --mount=from=uv,source=/uv,target=/usr/local/bin/uv \
    uv pip install --python /opt/venv/bin/python3 --no-cache --no-deps \
        -r /tmp/requirements.lock \
    && python3 -c "import torch, torchvision; assert torch.__version__.startswith('2.9.1'); assert torchvision.__version__.startswith('0.24.0')"

ENV HOME=/opt/comfyui/user \
    PYTHONUNBUFFERED=1

RUN mkdir -p /opt/comfyui/input /opt/comfyui/output /opt/comfyui/temp \
        /opt/comfyui/models /opt/comfyui/custom_nodes /opt/comfyui/user \
    && chown -R 1000:1000 /opt/comfyui

WORKDIR /opt/comfyui
USER 1000:1000
EXPOSE 8188
HEALTHCHECK --interval=10s --timeout=5s --start-period=60s --retries=6 \
    CMD ["python3", "-c", "import urllib.request; urllib.request.urlopen('http://127.0.0.1:8188/system_stats', timeout=3)"]
CMD ["python3", "main.py", "--listen", "0.0.0.0", "--port", "8188"]
