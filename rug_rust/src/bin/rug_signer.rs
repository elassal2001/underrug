use std::fs;
use std::path::Path;

use base64::Engine as _;
use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};

fn print_usage() {
    eprintln!("Usage:");
    eprintln!("  rug_signer keygen <private_key_out.b64>");
    eprintln!("  rug_signer sign <private_key.b64> <version> <binary_path>");
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        print_usage();
        std::process::exit(1);
    }

    match args[1].as_str() {
        "keygen" => {
            let out_path = Path::new(&args[2]);
            let mut seed = [0u8; 32];
            getrandom::getrandom(&mut seed).expect("OS RNG failed");
            let signing_key = SigningKey::from_bytes(&seed);
            let priv_b64 = base64::engine::general_purpose::STANDARD.encode(signing_key.to_bytes());
            let pub_b64 =
                base64::engine::general_purpose::STANDARD.encode(signing_key.verifying_key().to_bytes());
            if let Some(parent) = out_path.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = fs::create_dir_all(parent);
                }
            }
            fs::write(out_path, format!("{}\n", priv_b64)).expect("Failed to write private key");
            println!("PRIVATE_KEY_FILE={}", out_path.display());
            println!("PUBLIC_KEY_B64={}", pub_b64);
        }
        "sign" => {
            if args.len() < 5 {
                print_usage();
                std::process::exit(1);
            }
            let priv_raw = fs::read_to_string(&args[2]).expect("Failed to read private key file");
            let priv_bytes = base64::engine::general_purpose::STANDARD
                .decode(priv_raw.trim())
                .expect("Invalid base64 private key");
            let priv_arr: [u8; 32] = priv_bytes
                .try_into()
                .expect("Private key must decode to 32 bytes");
            let signing_key = SigningKey::from_bytes(&priv_arr);

            let version = args[3].trim();
            let bin_bytes = fs::read(&args[4]).expect("Failed to read target binary");
            let file_size = bin_bytes.len() as u64;

            let mut hasher = Sha256::new();
            hasher.update(&bin_bytes);
            let digest = hasher.finalize();
            let mut sha256_hex = String::with_capacity(64);
            for b in digest {
                sha256_hex.push_str(&format!("{:02x}", b));
            }

            let canonical = format!("under-the-rug:{}:{}:{}", version, file_size, sha256_hex);
            let sig = signing_key.sign(canonical.as_bytes());
            let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.to_bytes());

            println!("VERSION={}", version);
            println!("FILE_SIZE={}", file_size);
            println!("SHA256={}", sha256_hex);
            println!("ED25519_SIG={}", sig_b64);
        }
        _ => {
            print_usage();
            std::process::exit(1);
        }
    }
}
