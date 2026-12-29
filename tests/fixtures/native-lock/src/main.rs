fn main() {
    let _tls = openssl::ssl::SslContextBuilder::new(openssl::ssl::SslMethod::tls()).unwrap();
    let _pcm = alsa::pcm::PCM::new("null", alsa::Direction::Playback, false).unwrap();
    println!("{}; ALSA null opened", openssl::version::version());
}
