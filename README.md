# Peter Mail

Cliente de e-mail nativo para Windows, escrito em Rust: leve, rápido e com tudo criptografado.

- Qualquer conta IMAP/SMTP (Gmail, Outlook, iCloud, Yahoo, servidores próprios), com login moderno (OAuth2) opcional para Google e Microsoft
- Senhas, tokens **e o cache de e-mails** criptografados com XChaCha20-Poly1305; a chave fica no Gerenciador de Credenciais do Windows
- Push (IMAP IDLE) com notificações, busca no servidor, rascunhos, formatação, autocompletar contatos
- E-mails em HTML via WebView2, sem scripts e com imagens externas bloqueadas por padrão
- Atualização automática pelas Releases, com assinatura Ed25519 conferida antes de instalar

## Instalar

Baixe o `.zip` da [última release](https://github.com/srviniaviz/peter-mail/releases/latest), extraia e rode:

```powershell
powershell -ExecutionPolicy Bypass -File install.ps1
```

Isso instala em `%LOCALAPPDATA%\Programs\PeterMail` (sem precisar de administrador) e cria atalhos. Para remover: `install.ps1 -Uninstall`.

## Compilar

```powershell
cargo build --release
```

## Publicar uma versão

1. Suba a versão em `Cargo.toml` (ex.: `0.2.0`) e faça commit.
2. `git tag v0.2.0 && git push origin main v0.2.0`

O workflow `release.yml` compila, roda os testes, assina o executável com o segredo `PETERMAIL_SIGNING_KEY` e publica a release. Os apps instalados encontram a versão nova em até 6 horas (ou na hora, em Configurações → Atualizações).

Fontes Instrument Sans, Newsreader e JetBrains Mono sob a SIL Open Font License.
