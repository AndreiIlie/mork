# The base image of the container demo with the real Vibe: the client that Mork is tried with, for the image's user.
FROM node:24-trixie
RUN apt-get update \
    && apt-get install -y --no-install-recommends python3-venv \
    && rm -rf /var/lib/apt/lists/*
RUN python3 -m venv /opt/vibe \
    && /opt/vibe/bin/pip install --no-cache-dir mistral-vibe==3.2.9 \
    && ln -s /opt/vibe/bin/vibe-app-server /usr/local/bin/vibe-app-server
