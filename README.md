<p align="center">
  <img src="data/icons/hicolor/256x256/apps/io.github.mateusseiboth.CapivaRDP.png" width="160" alt="CapivaRDP">
</p>

<h1 align="center">CapivaRDP</h1>

<p align="center">Cliente de Área de Trabalho Remota (RDP) para GNOME, feito em Rust + GTK4/libadwaita sobre o FreeRDP 3.</p>

## Recursos

| | |
|---|---|
| **Vídeo** | H.264 AVC444 / AVC420 (FFmpeg com VA-API + fallback OpenH264), RemoteFX, Progressive |
| **Tela** | Janela, tela cheia, todos os monitores ou monitores escolhidos, span, resolução dinâmica, escala HiDPI |
| **Arquivos** | Arraste arquivos para a janela → aparecem em `\\tsclient\CapivaRDP` **e** na área de transferência (Ctrl+V na sessão) |
| **Área de transferência** | Texto, imagens e arquivos |
| **Dispositivos** | Som, microfone, webcam (RDPECAM), impressoras (CUPS), smartcard (PC/SC), USB, pastas compartilhadas |
| **Rede** | RD Gateway, RemoteApp, Wake-on-LAN, reconexão automática, perfis de rede |
| **Segurança** | Senhas no chaveiro do sistema (portal Secret), diálogo de confiança de certificado, senha passada ao FreeRDP por *file descriptor* (nunca na linha de comando) |
| **Integração** | Importa/exporta `.rdp`, abre `.rdp` pelo gerenciador de arquivos, conexão rápida `usuário@host:porta`, `capivardp --connect NOME` |
| **Motores** | X11 (XWayland, mais completo) ou SDL3 (Wayland nativo), por conexão |

A cor de destaque segue a do sistema (portal XDG `accent-color`, via libadwaita).

## Compilar e instalar (Flatpak)

Requer `flatpak` e o Flathub configurado.

```sh
flatpak install --user flathub org.flatpak.Builder org.gnome.Sdk//51 org.freedesktop.Sdk.Extension.rust-stable//26.08
flatpak run org.flatpak.Builder --user --install --force-clean build-dir io.github.mateusseiboth.CapivaRDP.yml
flatpak run io.github.mateusseiboth.CapivaRDP
```

O primeiro build compila OpenH264, pcsc-lite e FreeRDP 3.33 (alguns minutos); os seguintes reaproveitam o cache.

## Desenvolvimento

`./dev-cargo.sh` roda o `cargo` dentro do SDK do GNOME, sem instalar Rust ou `-devel` no sistema:

```sh
./dev-cargo.sh check
./dev-cargo.sh test
./dev-cargo.sh clippy
```

### Estrutura

```
src/
  main.rs       aplicação, linha de comando
  window.rs     janela principal, sessões, arrastar e soltar
  editor.rs     editor de conexão
  session.rs    processo do FreeRDP, prompts de certificado, Wake-on-LAN
  rdp.rs        Connection → argumentos do FreeRDP, códigos de saída
  rdpfile.rs    importação/exportação .rdp (UTF-8/UTF-16)
  model.rs      modelo e persistência (JSON em ~/.var/app/…/config)
  secrets.rs    senhas (oo7 / portal Secret)
  transfer.rs   cópia para a pasta de transferência
```

## Limitações conhecidas

- Copiar arquivos **da máquina remota para cá** pela área de transferência precisa de FUSE, indisponível no sandbox. Use a pasta `\\tsclient\CapivaRDP` nesse sentido.
- Login Azure AD (AAD) ainda não está habilitado.
- A sessão abre numa janela própria do FreeRDP (não embutida na janela do app).

## Licença

GPL-3.0-or-later. FreeRDP é Apache-2.0; OpenH264 é BSD-2-Clause.
