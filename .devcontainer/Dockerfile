FROM ubuntu:24.04

RUN apt update && DEBIAN_FRONTEND=noninteractive apt install -y \
    sudo \
    curl \
    git \
    build-essential \
    clang \
    cmake \
    pkg-config \
    zlib1g \
    zlib1g-dev \
    libssl-dev \
    libffi-dev \
    libyaml-dev

ARG USER=ubuntu
RUN adduser $USER sudo && echo '%sudo ALL=(ALL) NOPASSWD:ALL' >> /etc/sudoers
USER $USER

RUN curl https://mise.run | sh \
    && echo 'eval "$(~/.local/bin/mise activate bash)"' >> ~/.bashrc \
    && echo 'export LD_LIBRARY_PATH=$LD_LIBRARY_PATH:$HOME/.local/share/mise/installs/ruby/3.2/lib' >> ~/.bash_profile

COPY mise.toml /workspaces/baml/mise.toml

WORKDIR /workspaces/baml/

ENV PATH="/home/${USER}/.local/bin:/home/${USER}/.local/share/mise/shims:${PATH}"
RUN mise settings add idiomatic_version_file_enable_tools "[]" \
    && mise trust \
    && mise install python \
    && pip install --user pipx \
    && mise install

