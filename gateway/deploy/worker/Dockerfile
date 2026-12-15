FROM alpine:3.22
RUN mkdir -p /work/.codex && chown -R 1000:1000 /work
USER 1000:1000
WORKDIR /work
ENV HOME=/work CODEX_HOME=/work/.codex
ENTRYPOINT ["/usr/local/bin/codex","app-server","--listen","stdio://"]
