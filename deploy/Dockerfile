FROM scratch
COPY --chmod=0555 family-server family-migrate /
USER 10001:10001
EXPOSE 8080
ENTRYPOINT ["/family-server","--root","/data"]
CMD ["serve","--bind","0.0.0.0:8080"]
