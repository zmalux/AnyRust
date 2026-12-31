<p align="center">
  <img src="crates/app/assets/icon.svg" width="112" alt="">
</p>
<h1 align="center">AnyRust</h1>
<p align="center">
  Acesso remoto entre PC e celular, nos dois sentidos, escrito em Rust.<br>
  Conexão direta, atraso baixo e criptografia de ponta a ponta.
</p>

<p align="center">
  <img src="docs/inicio.png" width="820" alt="Tela inicial, com o ID do aparelho, a barra de endereço e as sessões recentes com miniatura">
</p>
<p align="center">
  <img src="docs/sessao.png" width="820" alt="Um computador controlando outro pelo AnyRust, com o atraso da imagem na barra de cima">
</p>

<p align="center">
  <a href="https://github.com/zmalux/AnyRust/releases/latest"><b>Baixar para Windows e Android</b></a>
</p>

## O que ele faz

| De | Para | Como fica |
|---|---|---|
| PC | PC | Mouse, teclado com acentos, atalhos, vários monitores, copiar e colar, envio de arquivos |
| Celular | PC | Trackpad ou toque direto, pinça para ampliar, rolagem com dois dedos, barra com Esc, Ctrl, Alt, Win, setas e F1 a F12 |
| PC | Celular | Clique vira toque, arrastar vira deslizar, a roda rola a tela, e há botões de Voltar, Início e Recentes |
| Celular | Celular | O toque passa direto, com toque longo |

Feito para **Windows 10 e 11**, **Android 8 ou mais novo** e **Linux com X11**.

| Sistema | O que já foi testado |
|---|---|
| Linux (X11) | Sessão completa entre duas telas: imagem, mouse, teclado, pedido, senha, permissões |
| Windows | Imagem e controle em um PC real, a partir de um celular Android. Abrir como administrador, da 0.4, ainda não |
| Android | Controlando um PC, em um celular real. Sendo controlado, só no emulador com Android 11 |

## Instalar

Os arquivos estão em [Releases](https://github.com/zmalux/AnyRust/releases/latest).

| Arquivo | Para quê |
|---|---|
| `AnyRust-Instalador.exe` | Windows, com atalhos, desinstalador e liberação no firewall |
| `AnyRust.exe` | Windows, sem instalar |
| `AnyRust.apk` e `AnyRust-controle-total.apk` | Android. Veja [qual escolher](#qual-apk-instalar) |

Os arquivos não têm assinatura digital paga, então o Windows pode avisar que o autor é
desconhecido. Para conferir se o download é o mesmo daqui, compare com `SHA256SUMS.txt`.

### Abrir junto com o Windows

Em **Configurações**, **Geral e conexão**, marque **Abrir o AnyRust junto com o Windows**.
Ele abre minimizado quando você entra na sua conta. Instalado, ele já abre como
administrador, sem perguntar. Sem instalar, abre sem essa permissão.

## Como usar

1. Abra o AnyRust nos dois aparelhos.
2. No que vai controlar, digite o **ID** do outro na barra de cima e aperte Enter.
3. No outro, escolha o que liberar e toque em **Aceitar**.

No Windows, o AnyRust pede permissão de administrador ao abrir. Sem ela, ele funciona,
mas o sistema recusa cliques em janelas de administrador, como o Gerenciador de
Tarefas. No celular aparece o cursor do próprio PC, com a aparência que ele tem lá.

Para entrar em um aparelho sem ninguém por perto, crie uma senha nele em
**Configurações**, **Segurança**. Quem se conecta digita a senha uma vez e pode
marcar **Não pedir mais a senha**.

Cada sessão abre em uma aba, e dá para manter várias ao mesmo tempo. Os aparelhos
já acessados ficam na tela inicial, com uma miniatura da última imagem, e podem
virar favoritos ou ganhar outro nome. Os que estão com o AnyRust aberto na mesma
rede aparecem sozinhos em **Encontrados**.

O ID basta, na mesma rede ou em redes diferentes, como o Wi-Fi de casa e os dados
do celular. Na mesma rede também dá para digitar o endereço IP. Veja
[Pela internet](#pela-internet).

### Se o aparelho não for encontrado

Confira o ID e se os dois têm a mesma versão do AnyRust e internet. A tela inicial
diz **Pronto para conexões de qualquer lugar** quando o acesso pela internet está de
pé. Sem ele, os dois precisam estar no mesmo Wi-Fi, e uma VPN ligada em qualquer um
pode bloquear a rede local. Na Mullvad, ligue **Compartilhamento de rede local** em
**Configurações**, **Configurações de VPN**.

### Qual APK instalar

| Arquivo | O celular controla outros | O celular mostra a tela | O celular é controlado |
|---|---|---|---|
| `AnyRust.apk` | Sim | Sim | Não |
| `AnyRust-controle-total.apk` | Sim | Sim | Sim |

Os dois são para celulares de 64 bits (arm64).

O segundo usa o serviço de Acessibilidade, a única forma de um app comum tocar na
tela de outro. Em alguns países, o Brasil entre eles, o Play Protect bloqueia
apps com esse serviço quando o APK vem da internet. A instalação por cabo USB está
em [docs/instalar-no-celular.md](docs/instalar-no-celular.md).

Para ser controlado, o celular precisa de duas autorizações: ativar o AnyRust em
Acessibilidade, uma vez, e confirmar o compartilhamento da tela ao aceitar a
conexão. Se o Android disser que a configuração é restrita, abra as informações do
app, toque nos três pontos e escolha **Permitir configurações restritas**.

### Gestos no celular controlando um PC

<img src="docs/toque.png" width="820" alt="Sessão no celular, com a imagem na tela toda e um botão flutuante">

A imagem ocupa a tela toda. O botão flutuante abre o teclado, as teclas especiais
e as opções, e pode ser arrastado para onde não atrapalhar.

| Gesto | Trackpad | Toque direto |
|---|---|---|
| Um dedo | Move o cursor | Arrasta |
| Toque | Clica onde está o cursor | Clica onde tocou |
| Segurar | Segura o botão, para arrastar | Botão direito |
| Toque com dois dedos | Botão direito | Botão direito |
| Toque com três dedos | Botão do meio | Botão do meio |
| Dois dedos deslizando | Rola | Rola, ou passeia pela imagem ampliada |
| Pinça | Amplia | Amplia |

## Por que o atraso é baixo

- **Caminho mais curto.** Os aparelhos se conectam direto, por QUIC sobre UDP. Um
  servidor só entra se a rede impedir.
- **Nada de fila.** Poucos quadros viajam ao mesmo tempo. Se a rede aperta, o app
  pula para a imagem mais nova e reduz a taxa antes que o atraso apareça.
- **Movimento sem espera.** A posição do mouse vai em pacotes avulsos. Um pacote
  perdido não segura os seguintes.
- **Cursor local.** O ponteiro se move na hora, sem esperar a imagem voltar.
- **Android sem cópias.** A tela vai da GPU direto para o codificador do celular,
  e o Wi-Fi sai do modo de economia durante o uso.

Do clique até a imagem mudar, em 1080p, com a sessão inteira no caminho e a rede
simulada numa máquina Linux de 4 núcleos:

| Rede | Metade das vezes, até | 95% das vezes, até |
|---|---|---|
| Sem atraso | 29 ms | 35 ms |
| Ping de 20 ms | 47 ms | 54 ms |
| Ping de 20 ms, 2% de perda | 48 ms | 89 ms |
| Ping de 80 ms, 1% de perda | 110 ms | 236 ms |

A conta não inclui o tempo do monitor nem da captura real da tela. Para repetir:

```sh
cargo run --release -p anyrust-core --example latency -- 10 2   # ida em ms, perda em %
```

## Segurança

- A senha nunca trafega. Ela é conferida com SPAKE2, amarrado à conexão TLS 1.3,
  o que impede testar senhas offline e denuncia um intermediário.
- O ID é calculado do certificado do aparelho. Quando você conecta por ID, o app
  confere se quem respondeu é mesmo o dono dele.
- Um servidor no caminho vê endereços IP e o volume de dados. Não vê a tela, a senha nem o que é digitado.
- Sem senha definida, só entra quem a pessoa aceitar na tela. Três recusas em um
  minuto fazem os pedidos seguintes serem ignorados por um tempo.
- Depois de 5 senhas erradas há uma pausa de 30 segundos.
- Quem está sendo acessado sempre vê o aviso, com o botão **Encerrar**, e pode
  tirar ou devolver o controle, o copiar e colar e o envio de arquivos no meio da
  sessão. Quem confere essas permissões é o aparelho acessado.
- A entrada automática vale para o certificado do aparelho, não para o ID. Trocar
  a senha cancela todas.

- O AnyRust não tem terminal remoto e não abre os arquivos que recebe. No Windows e
  no Linux ele ainda pede ao sistema para ser proibido de iniciar qualquer outro
  programa, o que atrapalha até quem explore uma falha nele.
- Arquivos recebidos vão para `Downloads/AnyRust/Recebidos`, com nome limpo e a
  marca de "veio da internet" no Windows.
- Durante uma sessão, a tela de segurança fica travada, e permissões só podem ser
  devolvidas com o controle bloqueado. Quem controla não deixa porta aberta.
- No Windows, a senha e a chave do aparelho ficam cifradas com a conta do usuário.

Quem recebe o **controle** do mouse e do teclado pode fazer o que você faria,
inclusive abrir programas. Só aceite quem você conhece. Os limites e como avisar de
uma falha estão em [SECURITY.md](SECURITY.md).

> Use só em aparelhos seus ou com autorização do dono. Desconfie de quem ligar
> pedindo seu ID ou mandando aceitar uma conexão.

## Pela internet

Não precisa configurar nada. O AnyRust usa o [iroh](https://iroh.computer), também em
Rust, que liga os dois aparelhos direto quando os roteadores permitem. Quando não
permitem, os dados passam, cifrados de ponta a ponta, pelos servidores públicos do
projeto.

Esses servidores são gratuitos e têm limite de velocidade. Enquanto a sessão passa por
um deles, a imagem cai para 960 pixels e poucos quadros por segundo, e volta à qualidade
escolhida assim que o caminho direto abre. O número em ms, no alto da sessão, mostra
qual está em uso. Além disso, segundo os próprios
[autores](https://docs.iroh.computer/iroh-services/relays/public), servem para
desenvolvimento e uso pessoal, sem garantia de funcionamento. Quem for distribuir o
AnyRust para muita gente deve manter servidores próprios.

Para usar só na rede local, desmarque a opção em **Configurações**, **Geral e
conexão**.

### Servidor próprio (opcional)

O AnyRust também tem o seu servidor, para quem não quer depender dos públicos. Ele é
leve, e uma VPS pequena com IP público basta:

```sh
anyrust-server            # portas UDP 21710 e 21711
```

Libere as duas portas UDP no firewall e coloque o endereço em **Configurações**,
nos dois aparelhos. Com Docker:

```sh
docker build -t anyrust-server .
docker run -d --restart unless-stopped -p 21710-21711:21710-21711/udp -v anyrust:/data anyrust-server
```

## Compilar

```sh
cargo build --release -p anyrust-app       # aplicativo de computador
cargo build --release -p anyrust-server    # servidor
cargo test --workspace
scripts/build-installer.sh target/release/anyrust.exe   # instalador, com o NSIS
```

É preciso Rust 1.95 ou mais novo e um compilador C++. No Linux, instale também
`libxkbcommon-dev`. Para o APK, defina `ANDROID_HOME` e rode
`scripts/build-apk.sh`, com `CONTROLE=1` para a versão de controle total.

```
crates/core      protocolo, rede, criptografia, vídeo e gestos
crates/app       interface (egui) e a parte de cada sistema
crates/server    ponto de encontro e relay
installer        instalador para Windows (NSIS)
android          manifesto e a camada fina em Java que o Android exige
```

## O que ainda não tem

- Som, gravação da sessão e chat
- Compartilhar a tela de Linux com Wayland, e versões para macOS e iPhone
- Codificação de vídeo pela placa de vídeo no computador; hoje é pelo processador
- Controlar janelas abertas como administrador no Windows, a menos que o AnyRust
  também seja aberto como administrador

## Licença

[MIT](LICENSE). O vídeo usa o [OpenH264](https://github.com/cisco/openh264), da
Cisco, sob licença BSD. O H.264 é coberto por patentes em alguns países, o que
pode exigir licença para uso comercial.

AnyRust é um projeto independente, sem ligação com a AnyDesk.
