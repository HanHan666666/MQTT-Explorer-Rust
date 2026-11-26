//! Per-connection TLS policy for the classic certificate validation switch.

use std::sync::Arc;

use mqtt311::tokio_rustls::rustls::{
    self, ClientConfig, DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject},
    sign::{CertifiedKey, SingleCertAndKey},
};

use crate::Error;

#[derive(Debug)]
struct UnverifiedBroker(WebPkiSupportedAlgorithms);

impl ServerCertVerifier for UnverifiedBroker {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    // Skip trust and name checks, but still require the peer to prove it has
    // the private key for the certificate it presented during the handshake.
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, signature, &self.0)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, signature, &self.0)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_schemes()
    }
}

pub(super) fn without_server_validation(
    identity: Option<&(Vec<u8>, Vec<u8>)>,
) -> Result<mqtt311::TlsConfiguration, Error> {
    let provider = rustls::crypto::CryptoProvider::get_default()
        .cloned()
        .unwrap_or_else(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()));
    let verifier = Arc::new(UnverifiedBroker(provider.signature_verification_algorithms));
    let builder = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| Error::Transport(error.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(verifier);
    let config = if let Some(identity) = identity {
        let resolver = client_identity(identity, builder.crypto_provider())?;
        builder.with_client_cert_resolver(resolver)
    } else {
        builder.with_no_client_auth()
    };
    Ok(config.into())
}

pub(super) fn platform_roots_with_identity(
    identity: &(Vec<u8>, Vec<u8>),
) -> Result<mqtt311::TlsConfiguration, Error> {
    use mqtt311::TlsConfiguration;

    // Reuse the client's platform trust store without replacing its verifier.
    let TlsConfiguration::Rustls(mut config) = TlsConfiguration::try_default_rustls()
        .map_err(|error| Error::Transport(error.to_string()))?
    else {
        return Err(Error::Transport(
            "expected platform roots in a rustls client configuration".into(),
        ));
    };
    let resolver = client_identity(identity, config.crypto_provider())?;
    Arc::make_mut(&mut config).client_auth_cert_resolver = resolver;
    Ok(TlsConfiguration::Rustls(config))
}

fn client_identity(
    (cert, key): &(Vec<u8>, Vec<u8>),
    provider: &rustls::crypto::CryptoProvider,
) -> Result<Arc<SingleCertAndKey>, Error> {
    let chain = CertificateDer::pem_slice_iter(cert)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| Error::Transport("invalid client certificate PEM".into()))?;
    if chain.is_empty() {
        return Err(Error::Transport(
            "no client certificate found in PEM".into(),
        ));
    }
    let key = PrivateKeyDer::from_pem_slice(key)
        .map_err(|_| Error::Transport("invalid client private key PEM".into()))?;
    let identity = CertifiedKey::from_der(chain, key, provider)
        .map_err(|_| Error::Transport("invalid client certificate and private key pair".into()))?;
    Ok(Arc::new(SingleCertAndKey::from(identity)))
}
