FROM eclipse-mosquitto:2.0

USER root
RUN apk add --no-cache openssl python3
COPY entrypoint.sh proxy.py /fixture/
RUN chmod 755 /fixture/entrypoint.sh
EXPOSE 1883 8883 8080 8081 8888
ENTRYPOINT ["/fixture/entrypoint.sh"]
