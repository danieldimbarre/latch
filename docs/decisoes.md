# Decisões medidas

Cada escolha abaixo foi testada em código nativo na mesma máquina: Ryzen 5 PRO 4650G, 16 GB de RAM, Arc B580 (driver 32.0.101.9175), Windows 11 26200, monitor de 2560×1440 a 60 Hz. Os números valem para ela. Outra placa ou outro driver pode mudar o resultado, então repita o teste antes de reaproveitar uma conclusão.

O FFmpeg só aparece nas medições, para decodificar os clipes e calcular o VMAF. Ele não faz parte do Latch.

CPU em "Mc/s" são milhões de ciclos por segundo, contados pelo Windows. O tempo de CPU comum anda em passos de 15,6 ms e oscila demais para diferenças deste tamanho.

## Onde o tempo de CPU vai

Um trace de 8 s do Latch gravando, separado por módulo:

| Parte | Amostras |
|---|---|
| Driver da Intel e runtime do oneVPL | mais da metade |
| Kernel do Windows e pilha gráfica | cerca de 30 % |
| Threads de áudio, incluindo as do Windows | cerca de 10 % |
| Código do Latch | cerca de 1 % |

A conclusão guiou o resto: otimizar o código em Rust não muda nada. Só ajuda mandar menos quadros ao driver ou dar menos trabalho por quadro.

## Adotado

| Decisão | Medição |
|---|---|
| oneVPL em vez de Direct3D 12 Video nesta placa | Mesma imagem, um quinto da CPU |
| Desktop Duplication em vez de Windows.Graphics.Capture | Com jogo, 87 contra 115 Mc/s. Com a tela parada, a segunda faz o DWM gastar 60 % a mais |
| Devolver o quadro ao Windows logo após a conversão | Segurá-lo até o quadro seguinte reduziu os quadros capturados pela metade com a GPU cheia |
| Dormir até a tela mudar e pular quadros repetidos | 31 % menos ciclos no desktop. Em jogo não muda nada, porque todo quadro é novo |
| AV1 com blocos copiados dentro do quadro (IBC) e cenário de streaming de jogo | A melhor combinação medida: VMAF 96,5 com 19,3 Mbps e 84,2 com 6,8 Mbps, em 720p60 |
| Três B-frames em pirâmide | Mesma CPU que um ou sete |
| Dois quadros em voo | Igual a quatro com a GPU cheia e 67 MB a menos. Com um só, há travadas de até 25 ms |
| Ler o áudio com um timer de 20 ms | 24 Mc/s e 49 despertares por segundo. Com eventos, 32 a 38 Mc/s e 301 despertares, porque cada fonte avisa a cada 10 ms |
| Reservar o arquivo do buffer em passos | Um terço do custo de CPU por bloco na primeira volta. A velocidade é a mesma |
| Devolver a memória da inicialização após 10 s | Memória residente de 179 para 13 MB, sem contar o buffer |
| Desligar as threads internas do Direct3D | Pior quadro de 3,6 ms, contra 6 a 7 ms |

## Testado e descartado

| Ideia | Motivo |
|---|---|
| Thread dedicada para esperar o bitstream | 2 % mais ciclos. A espera já não segura a captura |
| `TargetUsage` 1 ou 7 em vez de 4 | Mesma CPU, dentro de 3 % |
| Enviar quadros em lotes de 4 ou 8 | Nenhum ganho com 4. Com 8, mais CPU e quadros atrasados |
| GOP de 3 a 6 s em vez de 2 s | No máximo 1,5 % de tamanho, com 0,06 a 0,14 a menos de VMAF. O clipe perderia precisão no corte |
| `StrictGOP` | Bytes idênticos |
| Prioridade de GPU menor para a captura (-2 e -7) | Mesmo FPS no jogo e mesmos quadros capturados com a placa a 100 % |
| Prealocar o arquivo inteiro do buffer | Mesma velocidade que reservar em passos, ocupando o espaço desde o início |
| `target-cpu=native` | Só afeta o 1 % que é código do Latch e impediria o programa de rodar em outros PCs |
| Ajustes extras de QP por tipo de quadro | Pior qualidade pelo mesmo tamanho |
| QVBR, LA_ICQ, ROI, dirty rects, `SkipFrame` e HyperEncode em AV1 | O driver recusa ou ignora. Vale repetir após uma atualização |

O flag `SINGLETHREADED` do Direct3D também não serve: o oneVPL recusa um dispositivo sem a proteção multithread (erro -16).

## Impacto no jogo

Um jogo sintético que ocupa a GPU inteira, com o Latch gravando em 1440p60:

| | Sem o Latch | Com o Latch |
|---|---|---|
| FPS médio | 190,9 | 189,0 |
| Quadro mais lento em 99 % | 6,12 ms | 6,32 ms |
| Quadro mais lento em 99,9 % | 6,39 ms | 6,79 ms |

## Limites conhecidos

- O bitrate não tem teto. A qualidade é fixa e o tamanho varia com a cena. O limite do buffer em megabytes evita surpresas, encurtando o replay.
- Pular quadros gera um arquivo de taxa variável. Alguns editores não lidam bem com isso, e a opção pode ser desligada.
- A exclusão de um aplicativo na faixa do desktop cobre o processo e os filhos diretos, não os netos.
