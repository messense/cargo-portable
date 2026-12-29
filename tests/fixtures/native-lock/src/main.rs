fn main() {
    let _tls = openssl::ssl::SslContextBuilder::new(openssl::ssl::SslMethod::tls()).unwrap();
    #[cfg(target_os = "linux")]
    let _pcm = alsa::pcm::PCM::new("null", alsa::Direction::Playback, false).unwrap();
    println!("{}", openssl::version::version());
}
