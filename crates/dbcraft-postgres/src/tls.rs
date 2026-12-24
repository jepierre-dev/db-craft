use std::error::Error;
use std::io;
use std::sync::Arc;

use dbcraft_core::{DbError, TlsMode};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{aws_lc_rs, verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
};
use tokio_postgres::config::SslMode;
use tokio_postgres_rustls::MakeRustlsConnect;

pub(crate) fn ssl_mode(required: Option<TlsMode>) -> SslMode {
    match required {
        Some(TlsMode::Verify | TlsMode::Encrypt) => SslMode::Require,
        Some(TlsMode::Disable) => SslMode::Disable,
        None => SslMode::Prefer,
    }
}

/// Builds the TLS side of a connection. Certificates are read each time, so one just added to
/// the system works without restarting the app.
pub(crate) async fn connector(required: Option<TlsMode>) -> Result<MakeRustlsConnect, DbError> {
    let provider = Arc::new(aws_lc_rs::default_provider());
    let builder = ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .map_err(|e| DbError::Connection(format!("no se pudo preparar el cifrado: {e}")))?;
    let config = if required == Some(TlsMode::Verify) {
        // Reads files or the system store: it must not block the async runtime.
        let roots = tokio::task::spawn_blocking(trusted_roots)
            .await
            .map_err(|e| DbError::Connection(format!("no se pudo preparar el cifrado: {e}")))?;
        builder.with_root_certificates(roots).with_no_client_auth()
    } else {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyServer(provider)))
            .with_no_client_auth()
    };
    Ok(MakeRustlsConnect::new(config))
}

/// Mozilla's list plus the authorities of this computer. Both are needed: Windows downloads
/// public authorities on demand, and only the system knows the private one of a company.
fn trusted_roots() -> RootCertStore {
    let mut roots = RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let native = rustls_native_certs::load_native_certs();
    for error in &native.errors {
        tracing::warn!("no se pudo leer un certificado del sistema: {error}");
    }
    roots.add_parsable_certificates(native.certs);
    roots
}

/// Explains a failed TLS negotiation and how to get past it. `None` if TLS was not the problem.
pub(crate) fn explain(err: &(dyn Error + 'static)) -> Option<DbError> {
    let mut cause = Some(err);
    while let Some(current) = cause {
        if let Some(tls) = as_rustls(current) {
            return Some(explain_rustls(tls));
        }
        if current.to_string() == "server does not support TLS" {
            return Some(DbError::Connection(
                "el servidor no admite conexiones cifradas. Si llegas a él por una VPN o un \
                 túnel SSH, elige «Sin cifrar» en Cifrado"
                    .to_string(),
            ));
        }
        cause = current.source();
    }
    None
}

/// `io::Error` hides the error it wraps from `source()`.
fn as_rustls<'a>(err: &'a (dyn Error + 'static)) -> Option<&'a rustls::Error> {
    err.downcast_ref::<rustls::Error>().or_else(|| {
        err.downcast_ref::<io::Error>()?
            .get_ref()?
            .downcast_ref::<rustls::Error>()
    })
}

fn explain_rustls(err: &rustls::Error) -> DbError {
    let rustls::Error::InvalidCertificate(reason) = err else {
        return DbError::Connection(format!("falló la negociación del cifrado ({err})"));
    };
    let problem = match reason {
        CertificateError::UnknownIssuer => {
            "ninguna autoridad conocida firma su certificado. Instala el certificado raíz de tu \
             proveedor en el sistema"
        }
        CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => {
            "su certificado es de otro servidor. Usa el nombre exacto que aparece en él"
        }
        CertificateError::Expired | CertificateError::ExpiredContext { .. } => {
            "su certificado ha caducado. Pide que lo renueven"
        }
        _ => "su certificado no es válido",
    };
    DbError::Certificate {
        reason: format!(
            "no se pudo comprobar la identidad del servidor: {problem}, o elige «Cifrar sin \
             verificar» en Cifrado si confías en la red"
        ),
        detail: err.to_string(),
    }
}

/// Accepts any certificate. The handshake signature is still checked, so the traffic can only
/// be read by whoever presented the certificate.
#[derive(Debug)]
struct AnyServer(Arc<CryptoProvider>);

impl ServerCertVerifier for AnyServer {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_text_is_never_a_silent_fallback_when_tls_is_required() {
        assert_eq!(ssl_mode(Some(TlsMode::Verify)), SslMode::Require);
        assert_eq!(ssl_mode(Some(TlsMode::Encrypt)), SslMode::Require);
        assert_eq!(ssl_mode(Some(TlsMode::Disable)), SslMode::Disable);
        assert_eq!(ssl_mode(None), SslMode::Prefer);
    }

    #[test]
    fn certificate_problems_are_found_inside_io_errors() {
        let tls = rustls::Error::InvalidCertificate(CertificateError::UnknownIssuer);
        let wrapped = io::Error::new(io::ErrorKind::InvalidData, tls);
        let explanation = explain(&wrapped).unwrap().to_string();
        assert!(explanation.contains("autoridad conocida"));
        assert!(explain(&io::Error::other("otro fallo")).is_none());
    }
}
