# Segurança

## Avisar de uma falha

Use **Security**, **Report a vulnerability**, neste repositório. O aviso fica
privado até a correção. Não abra uma issue pública com os detalhes.

## O que o AnyRust defende

| Ameaça | Defesa |
|---|---|
| Entrar sem autorização | Alguém aceita na tela, ou senha por SPAKE2. Cinco erros pausam as tentativas |
| Espionar ou alterar a conexão | TLS 1.3 dos dois lados. A senha confirma que não há intermediário |
| Terminal remoto (reverse shell) | O protocolo não tem comando para executar nada, e o processo se proíbe de abrir programas |
| Plantar uma DLL ou um executável | Pasta só para recebidos, nome limpo, marca de origem no Windows, DLLs buscadas só no sistema |
| Mensagens feitas para travar ou estourar memória | Tamanho máximo em cada mensagem, limite de conexões, arquivos e quadros, e contas que não estouram em silêncio |
| Deixar acesso para depois | Segurança travada durante a sessão. Trocar a senha cancela as entradas automáticas |
| Copiar a pasta de dados para outro PC | No Windows, senha e chave cifradas pela DPAPI |

## O que ele não defende

- **Quem recebeu o controle.** Mouse e teclado liberados permitem abrir programas,
  como se a pessoa estivesse sentada ali. Para mostrar sem esse risco, desmarque o
  controle ao aceitar.
- **O AnyRust como administrador.** No Windows ele pede essa permissão ao abrir, porque
  sem ela o sistema recusa cliques em janelas de administrador. Com ela, quem recebeu o
  controle também mexe nessas janelas. Para evitar, recuse o pedido ou desligue a opção
  em **Configurações**, **Geral e conexão**.
- **Abrir junto com o Windows como administrador.** Só a cópia instalada faz isso, por
  uma tarefa agendada. Ela fica em Arquivos de Programas, onde outro programa da sua
  conta não consegue trocar o executável para ganhar a permissão. A cópia avulsa abre
  sem ser administrador. Durante uma sessão, essa opção fica travada.
- **Quem sabe o seu ID, pela internet.** O endereço usado para achar o aparelho é
  calculado do ID. Quem sabe o ID consegue ver o IP do aparelho e atrapalhar que ele
  seja achado, anunciando-se no lugar dele. Não consegue se passar por ele nem ver a
  sessão: cada lado prova quem é com o próprio certificado, assinando um valor único
  da conexão. Se isso importar, desligue o acesso pela internet.
- **Um aparelho já invadido.** Um programa malicioso na mesma conta lê o que você lê.
- **Primeira conexão sem senha.** O ID tem cerca de 33 bits, e alguém com recursos
  conseguiria gerar um igual. Use senha se isso importar para você.
- **Engenharia reversa.** O código é aberto, e qualquer executável pode ser estudado.
  Por isso a segurança não depende de segredo no programa: não há chave, senha nem
  endereço escondido nele. Os binários saem sem símbolos, mas não usam packer nem
  ofuscação, que não impediriam a análise e fariam antivírus desconfiarem do app.

## Verificar

- `cargo test --workspace` inclui um teste que tenta abrir um terminal de dentro do
  processo protegido e exige que falhe.
- A CI procura falhas conhecidas nas dependências (RustSec) a cada envio e toda
  semana.
