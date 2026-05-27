FROM nikolaik/python-nodejs:python3.13-nodejs22

RUN apt-get update \
    && export DEBIAN_FRONTEND=noninteractive \
    && apt-get install -y --no-install-recommends \
    bash-completion \
    bat \
    bc \
    ca-certificates \
    coreutils \
    curl \
    diffutils \
    fd-find \
    file \
    findutils \
    fzf \
    gawk \
    gdb \
    git \
    grep \
    gzip \
    hyperfine \
    jq \
    less \
    lldb \
    lsof \
    make \
    man-db \
    nano \
    parallel \
    patch \
    pkg-config \
    procps \
    psmisc \
    ripgrep \
    sed \
    shellcheck \
    shfmt \
    strace \
    tar \
    time \
    tree \
    unzip \
    vim-tiny \
    xz-utils \
    yq \
    zip \
    zsh \
    && ln -sf /usr/bin/batcat /usr/local/bin/bat \
    && ln -sf /usr/bin/fdfind /usr/local/bin/fd \
    && apt-get clean \
    && rm -rf /var/lib/apt/lists/*
