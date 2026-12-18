//! Ferramenta do CI para assinar releases.
//!
//!   sign-release keygen                      -> imprime chave privada e pública (hex)
//!   sign-release sign <exe> <versão> > x.sig -> assina com a chave em PETERMAIL_SIGNING_KEY

use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("keygen") => {
            let k = SigningKey::generate(&mut rand::rngs::OsRng);
            println!("private {}", hex(&k.to_bytes()));
            println!("public  {}", hex(k.verifying_key().as_bytes()));
        }
        Some("sign") if args.len() == 4 => {
            let key_hex = std::env::var("PETERMAIL_SIGNING_KEY").expect("defina PETERMAIL_SIGNING_KEY");
            let key_hex = key_hex.trim();
            let bytes: Vec<u8> =
                (0..key_hex.len()).step_by(2).map(|i| u8::from_str_radix(&key_hex[i..i + 2], 16).expect("hex")).collect();
            let key = SigningKey::from_bytes(&bytes.try_into().expect("chave de 32 bytes"));
            let exe = std::fs::read(&args[2]).expect("ler exe");
            let version = args[3].trim_start_matches(['v', 'V']);
            // mesmo formato de updater::signed_message
            let msg = format!("peter-mail {version}\n{}", hex(&Sha256::digest(&exe)));
            print!("{}", hex(&key.sign(msg.as_bytes()).to_bytes()));
        }
        _ => {
            eprintln!("uso: sign-release keygen | sign <exe> <versão>");
            std::process::exit(2);
        }
    }
}
