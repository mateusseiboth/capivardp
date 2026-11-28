<p align="center">
  <img src="data/icons/hicolor/256x256/apps/io.github.mateusseiboth.CapivaRDP.png" width="160" alt="CapivaRDP">
</p>

<h1 align="center">CapivaRDP</h1>

<p align="center">Cliente de Área de Trabalho Remota (RDP) para GNOME, feito em Rust + GTK4/libadwaita sobre o FreeRDP 3.</p>

## Recursos

| | |
|---|---|
| **Vídeo** | H.264 AVC444 / AVC420 (FFmpeg da extensão codecs-extra, com VA-API), RemoteFX, Progressive |
| **Tela** | Janela, tela cheia, todos os monitores ou monitores escolhidos, span, resolução dinâmica, escala HiDPI |
| **Arquivos** | Arraste arquivos para a janela → aparecem em `\\tsclient\CapivaRDP` **e** na área de transferência (Ctrl+V na sessão) |
| **Área de transferência** | Texto, imagens e arquivos |
| **Dispositivos** | Som, microfone, webcam (RDPECAM), impressoras (CUPS), smartcard (PC/SC), USB, pastas compartilhadas |
| **Rede** | RD Gateway, RemoteApp, Wake-on-LAN, reconexão automática, perfis de rede |
| **Segurança** | Senhas no chaveiro do sistema (portal Secret), diálogo de confiança de certificado, senha passada ao FreeRDP por *file descriptor* (nunca na linha de comando) |
| **Integração** | Importa/exporta `.rdp`, abre `.rdp` pelo gerenciador de arquivos, conexão rápida `usuário@host:porta`, `capivardp --connect NOME` |
| **Sessão na janela** | A área de trabalho remota aparece dentro do app. **Voltar** (canto superior esquerdo) retorna à lista sem desconectar; clique na sessão ativa para voltar a ela. Tela cheia com F11. |
| **Motores** | Embutido (padrão), ou janela separada X11/SDL3 — multimonitor e RemoteApp sempre usam janela separada |

A cor de destaque segue a do sistema (portal XDG `accent-color`, via libadwaita).

## Compilar e instalar (Flatpak)

Requer `flatpak` e o Flathub configurado.

```sh
flatpak install --user flathub org.flatpak.Builder org.gnome.Sdk//51 org.freedesktop.Sdk.Extension.rust-stable//26.08
flatpak run org.flatpak.Builder --user --install --force-clean build-dir io.github.mateusseiboth.CapivaRDP.yml
flatpak run io.github.mateusseiboth.CapivaRDP
```

O primeiro build compila pcsc-lite e FreeRDP 3.33 (alguns minutos); os seguintes reaproveitam o cache.
O build do app é offline: as crates vêm de `cargo-sources.json`. Depois de mudar dependências, rode `./gen-cargo-sources.sh`.

## Desenvolvimento

`./dev-cargo.sh` roda o `cargo` dentro do ambiente de build do Flatpak (SDK do GNOME + FreeRDP do manifesto), sem instalar Rust ou `-devel` no sistema. Na primeira vez ele prepara `build-deps/`:

```sh
./dev-cargo.sh check
./dev-cargo.sh test
./dev-cargo.sh clippy
```

### Estrutura

```
csrc/capi.c     ponte C sobre a libfreerdp (desenho GDI/H.264, entrada, clipboard, resolução dinâmica)
src/
  main.rs       aplicação, linha de comando
  window.rs     janela principal, sessões, arrastar e soltar
  editor.rs     editor de conexão
  embedded.rs   sessão dentro da janela: widget, teclado/mouse, cursor, clipboard
  session.rs    sessão em janela externa (processo do FreeRDP), Wake-on-LAN
  rdp.rs        Connection → argumentos do FreeRDP, códigos de saída
  rdpfile.rs    importação/exportação .rdp (UTF-8/UTF-16)
  model.rs      modelo e persistência (JSON em ~/.var/app/…/config)
  secrets.rs    senhas (oo7 / portal Secret)
  transfer.rs   cópia para a pasta de transferência
```

## Publicação no Flathub

- `build-aux/demo/screenshots.sh` abre o app com conexões de demonstração (as suas não são tocadas) para tirar as capturas da loja — salve em `data/screenshots/` (`connections.png`, `editor.png`, `session.png`).
- `build-aux/flathub/make-manifest.sh v0.1.0` gera o manifesto de envio a partir da tag publicada.
- `build-aux/flathub/PR.md` tem o passo a passo e o texto do pull request.

## Limitações conhecidas

- Copiar arquivos **da máquina remota para cá** pela área de transferência precisa de FUSE, indisponível no sandbox. Use a pasta `\\tsclient\CapivaRDP` nesse sentido.
- Login Azure AD (AAD) ainda não está habilitado.
- No modo embutido, o cursor remoto aparece em tamanho físico em telas HiDPI.

## Licença

GPL-3.0-or-later. FreeRDP é Apache-2.0.
