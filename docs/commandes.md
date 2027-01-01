# Commandes de Serge Code

Deux sortes de commandes : celles du programme, tapées dans un terminal
(`serge-code …`), et celles de la console, tapées dans Serge Code lui-même
(`/…`). Cette page les liste toutes, avec ce qu'elles attendent.

*English version: [commands.md](commands.md).*

## Commandes du programme

Entre crochets : facultatif. En majuscules : une valeur à donner.

| Commande | Arguments et options | Ce qu'elle fait |
| --- | --- | --- |
| `serge-code` | `[--plan]` | Ouvre la console dans le dossier courant. Démarre le service s'il ne tourne pas. `--plan` : la session démarre en mode plan |
| `serge-code run DEMANDE…` | `[--cwd DOSSIER]` `[--plan]` `[--json]` | Envoie une demande, affiche la réponse et s'arrête. Code de sortie 0 si le travail a abouti. `--cwd` : dossier de travail (par défaut le dossier courant). `--json` : sort les événements en JSON, un par ligne, pour un script. `@chemin` dans la demande joint un fichier |
| `serge-code sessions` | | Liste les sessions |
| `serge-code status` | | État du service : version, modèle, dossiers autorisés, adresse du site de suivi |
| `serge-code stop` | | Arrête le service |
| `serge-code daemon` | | Lance le service au premier plan. Inutile en temps normal : il démarre tout seul |
| `serge-code service install` | | Installe le service permanent : il démarre avec la machine et redémarre s'il s'arrête |
| `serge-code service restart` | | Redémarre le service, par exemple après une mise à jour du programme |
| `serge-code service uninstall` | | Retire le service permanent |
| `serge-code folder add [CHEMIN]` | | Autorise un dossier et ses sous-dossiers (par défaut le dossier courant) |
| `serge-code folder list` | | Liste les dossiers autorisés |
| `serge-code site` | `[--bind IP]` `[--port N]` `[--public-url ADRESSE]` | Sans option : où est le site de suivi. `--bind` : `127.0.0.1` par défaut (cette machine seulement), `0.0.0.0` pour tous ses réseaux. `--port` : 4781 par défaut. `--public-url` : l'adresse sous laquelle un tunnel ou un proxy le publie ; `""` l'oublie. Voir « Publier le site de suivi » |
| `serge-code provider add` | | Ajoute un fournisseur de modèles. Pose les questions une à une : d'où vient la clé, le nom, la clé (saisie masquée), puis les modèles à garder |
| `serge-code provider list` | | Liste les fournisseurs et dit si chacun a sa clé |
| `serge-code provider remove NOM` | | Retire un fournisseur |
| `serge-code remote` | | État de l'accès distant : port, empreinte de cet hôte, appareils associés |
| `serge-code remote open` | `[--bind IP]` `[--port N]` `[--address ADRESSE]` | Ouvre le port de l'accès distant. `--bind` : l'adresse IP d'écoute, `127.0.0.1` par défaut (cette machine seulement), `0.0.0.0` pour tous ses réseaux. `--port` : 4780 par défaut. `--address` : l'adresse à donner aux appareils quand un tunnel ou un proxy est placé devant, par exemple `wss://code.example.org` ; `""` l'oublie. Les trois sont retenues, et le port peut être déplacé sans couper les appareils connectés |
| `serge-code remote close` | | Ferme le port et coupe toutes les connexions distantes |
| `serge-code remote pair [NOM]` | | Ouvre le port si besoin et affiche un jeton d'association, valable 10 minutes, pour un seul appareil, avec l'adresse à saisir sur l'appareil et l'empreinte de cet hôte. `NOM` : nom donné d'avance à l'appareil |
| `serge-code remote revoke APPAREIL` | | Oublie un appareil, par son nom ou son empreinte, et coupe ses connexions |
| `serge-code connect ADRESSE` | `[--token JETON]` `[--name NOM]` `[--plan]` | Ouvre la console sur un Serge Code distant. `ADRESSE` : `hôte:port`, ou l'adresse `https://` d'un tunnel. `--token` : le jeton, la première fois seulement. `--name` : nom de cet appareil chez l'hôte (par défaut le nom de la machine) |
| `serge-code --version` | | Version du programme |
| `serge-code COMMANDE --help` | | Aide d'une commande |

La variable d'environnement `SERGE_CODE_HOME=DOSSIER` range la configuration,
les données et le service dans ce dossier : c'est ainsi qu'on fait tourner une
deuxième instance, séparée, sur la même machine.

## Commandes de la console

Elles se tapent à la place d'un message. Leurs noms sont en anglais, les
mêmes partout ; ce que la console répond suit la langue de la machine.

### Sessions

| Commande | Argument | Ce qu'elle fait |
| --- | --- | --- |
| `/new` | | La prochaine demande ouvre une nouvelle session |
| `/sessions` | | Ouvre la liste des sessions : on en choisit une avec les flèches et Entrée |
| `/load N` | numéro de `/sessions`, ou identifiant | Ouvre cette session dans cet écran et réaffiche son histoire |
| `/remove` | | Supprime la session courante, après confirmation |
| `/projects` | | Ouvre la liste des dépôts Git des dossiers autorisés : on en choisit un |
| `/cd CHEMIN` ou `/cd N` | un chemin, ou un numéro de `/projects` | Change le dossier où la prochaine session travaillera |
| `/folders` | | Liste les dossiers autorisés |
| `/authorize [CHEMIN]` | un chemin ; par défaut le dossier courant | Autorise un dossier et ses sous-dossiers |

### Travail

| Commande | Argument | Ce qu'elle fait |
| --- | --- | --- |
| `/go` | | Lance le travail sur les messages en attente |
| `/unqueue N` | numéro du message en attente | Retire ce message de la file |
| `/stop` | | Interrompt le travail en cours |
| `/mode [plan\|auto]` | sans argument : bascule | `plan` : le modèle lit et propose, sans rien écrire ni lancer. `auto` : il travaille librement dans les dossiers autorisés. Choisir `plan` pendant un travail arrête tout de suite les écritures et les commandes |
| `/test` | | Lance les tests du projet sans aucun modèle : les commandes notées sous `[tests]` dans `.serge-code/project.toml` (`commands = ["…", "…"]`), l'une après l'autre, avec le compte des tests au fil de l'eau. Ça ne coûte rien, et le modèle apprend ce qu'ils ont donné avec ton message suivant. La première fois, quand le projet n'en note aucune, un modèle les trouve, les essaie et les y écrit |
| `/cost`, `/usage` | | Coût de la session, en dollars et en jetons ; pendant un tour, ce qu’il a dépensé jusque-là par rôle |
| `/notifications` | | Ce qui s'est passé dans toutes les sessions (terminé, en échec, question posée), le plus récent d'abord. En choisir une ouvre sa session. Pendant que tu es dans une session, ce qu'une autre a à dire s'affiche en haut à droite jusqu'à ce que tu le lises |
| `/watch [cancel N]` | sans argument : la liste | Ce que les sessions attendent pour reprendre seules : un modèle qui dépend de quelque chose qui n'est pas prêt (une version à paraître, une image en cours de construction) arme une attente et est réveillé le moment venu, sans console ouverte. La liste donne le prochain regard de chacune ; `/watch cancel N` en abandonne une. Une attente qui dure est regardée de moins en moins souvent (`[watch] slow_down = false` l'empêche) |
| `/report [N\|all] [QUESTION]` | sans argument : le dernier échange | Un rapporteur, un modèle qui n'a pas participé au travail, relit le compte rendu du dernier échange et raconte en langage courant qui a fait quoi : comment le chef d'équipe a compris la demande, ce qu'il a demandé mot pour mot à chaque développeur, ce qu'ont dit le relecteur et l'intégrateur, ce qui a changé, ce que chaque rôle a coûté et ce qui ressort. `N` : les N derniers échanges, comparés entre eux ; `all` : toute la session. Une question à la suite reçoit sa réponse en premier : `/report 2 pourquoi le second a-t-il coûté bien plus cher ?`. Le rapporteur est le modèle principal de la session (le chef d'équipe, ou le modèle seul) ; il ne fait que lire ; son coût s'affiche comme celui d'un tour. Le rapport ne fait pas partie de la conversation avec les modèles |
| `/copy` | | Copie la dernière réponse du modèle, ou le dernier rapport, dans le presse-papiers du terminal |

### Git

| Commande | Argument | Ce qu'elle fait |
| --- | --- | --- |
| `/diff` | | Affiche les changements du dossier de la session |
| `/worktree` | | Passe la session dans un worktree à elle, sur sa propre branche. Avant le premier message : la session qui commence y travaillera dès le départ |
| `/commit [PRÉCISION]` | texte libre, facultatif | Fait préparer et faire un commit (c'est un skill) |
| `/mr [PRÉCISION]` | texte libre, facultatif | Fait ouvrir une demande de fusion, GitHub ou GitLab (c'est un skill) |

### Skills

| Commande | Argument | Ce qu'elle fait |
| --- | --- | --- |
| `/skills` | | Liste les skills disponibles |
| `/NOM-DU-SKILL [PRÉCISION]` | texte libre, facultatif | Lance ce skill, par exemple `/review-diff` ou `/write-tests le module panier` |

### Modèles et fournisseurs

| Commande | Argument | Ce qu'elle fait |
| --- | --- | --- |
| `/mcp` | | Les connecteurs : des serveurs MCP dont le chef (ou le modèle seul) reçoit les outils, en plus des siens. La liste dit l'état de chacun |
| `/mcp add NOM ADRESSE` | un nom, l'adresse `https://…` du serveur | Ajoute un connecteur et lit la liste de ses outils. Un serveur qui veut savoir qui l'appelle demande ensuite `/mcp signin` ou `/mcp token` |
| `/mcp signin NOM` | | Donne la page à ouvrir dans un navigateur pour se connecter. Sur la machine de Serge Code la connexion se termine seule ; depuis un autre appareil, copier l'adresse où le navigateur est arrivé et la donner avec `/mcp finish ADRESSE` |
| `/mcp token NOM` | | Donne un jeton, saisi masqué, à un serveur qui ne propose pas de connexion |
| `/mcp tools NOM` | | Les outils du connecteur : lecture, modifie, ou sans question |
| `/mcp confirm NOM writes\|always\|never` | | Quand l'accord est demandé avant un appel : avant ce qui modifie (par défaut), avant chaque outil, jamais |
| `/mcp trust NOM OUTIL`, `/mcp untrust NOM OUTIL` | | Ne plus demander pour cet outil, ou redemander |
| `/mcp on NOM`, `/mcp off NOM`, `/mcp refresh NOM`, `/mcp signout NOM`, `/mcp remove NOM` | | Remettre en service, éteindre, relire les outils, oublier la connexion, retirer |
| `/providers` | | Liste les fournisseurs |
| `/providers key NOM` | nom du fournisseur | Remplace sa clé, saisie masquée ; ses modèles et les rôles ne changent pas. Une clé que le fournisseur refuse n’est pas gardée |
| `/providers retirer NOM` | nom du fournisseur | Retire un fournisseur. L'ajout se fait par `serge-code provider add`, pour que la clé soit saisie masquée |
| `/models NOM` | nom du fournisseur | Liste les modèles que ce fournisseur propose, numérotés, avec prix et contexte quand ils sont connus |
| `/models NOM 1,3,5` ou `/models NOM tout` | numéros de la liste | Choisit les modèles gardés pour ce fournisseur |
| `/model` | | Montre le modèle et l'effort de chaque rôle pour la session, et dit quand un choix vient de la session ou du projet |
| `/model RÔLE fournisseur/modèle [EFFORT]` | rôle : `lead`, `developer`, `reviewer`, `integrator`, `summary`, `solo` | Change le modèle d'un rôle **pour cette session**, et son effort si on le donne. Avant le premier message, le choix vaut pour la session qui va commencer. Pour `developer`, le modèle et l'effort donnés deviennent les seuls que le chef d'équipe peut choisir pour une tâche ; une liste où il choisit s'écrit dans le fichier de configuration (`models`, `efforts`) |
| `/model RÔLE EFFORT` | par exemple `/model lead high` | Change seulement l'effort d'un rôle, pour cette session |
| `/model ROLE EFFORT --at-most` ou `--at-least` | | Pour `developer`, `reviewer` et `integrator`, dont le chef choisit l'effort à chaque travail : avec `--at-most`, l'effort donné est le plus haut qu'il peut prendre ; avec `--at-least`, le plus bas. Sans l'un ni l'autre, c'est toujours cet effort |
| `/model ROLE auto` | | Pour les trois mêmes rôles : le chef choisit librement parmi tous les efforts du modèle ; c'est le réglage par défaut quand aucun effort n'est fixé |
| `/model … --project` | à ajouter à l'une des deux formes ci-dessus | Enregistre le choix pour le projet, dans `.serge-code/project.toml` : il vaut pour toutes ses sessions |
| `/model … --global` | à ajouter à l'une des deux formes ci-dessus | Enregistre le choix dans la configuration générale |

Trois niveaux décident du modèle d'un rôle, le plus précis l'emporte : la
session, puis le projet, puis la configuration générale.

### Site de suivi

| Commande | Argument | Ce qu'elle fait |
| --- | --- | --- |
| `/site [--bind IP] [--port N] [--public-url ADRESSE]` | comme `serge-code site` | Sans option : où est le site de suivi ; avec : le déplace ou le publie |
| `/captures` | | Prend maintenant une version des captures des pages du projet, visible sur le site |

### Accès distant

| Commande | Argument | Ce qu'elle fait |
| --- | --- | --- |
| `/remote` | | État de l'accès distant |
| `/remote open [--bind IP] [--port N] [--address ADRESSE]` | comme `serge-code remote open` | Ouvre le port, ou le déplace |
| `/remote close` | | Ferme le port |
| `/remote pair [NOM]` | nom donné d'avance à l'appareil, facultatif | Affiche un jeton d'association |
| `/remote revoke NOM` | nom ou empreinte de l'appareil | Oublie un appareil |
| `/connect ADRESSE [JETON]` | adresse de l'hôte ; le jeton la première fois | Relie cet écran à un Serge Code distant |

### Divers

| Commande | Ce qu'elle fait |
| --- | --- |
| `/help` | Liste des commandes |
| `/quit` | Quitte l'écran ; le service continue |

## Dans un message

| Écriture | Effet |
| --- | --- |
| `@chemin/vers/fichier` | Joint ce fichier au message : image, PDF, texte ou autre. Le fichier est lu sur la machine où l'on tape |
| `o` ou `n`, seul sur la ligne | Répond à une demande d'autorisation d'écrire dans un nouveau dossier |
| une réponse, ou le numéro d'une proposition | Répond à une question posée par le modèle |

## Touches

| Touche | Effet |
| --- | --- |
| Entrée | Envoie le message. Selon le réglage `[console] send`, cela lance le travail (`direct`) ou met seulement le message en attente (`queue`, puis `/go`) |
| Ctrl-C | Interrompt le travail en cours |
| Ctrl-D | Quitte l'écran |

## Réglages

Les réglages sont dans `~/.config/serge-code/config.toml`, et ce qu'un projet
déclare dans `.serge-code/project.toml` à sa racine. Les deux sont décrits
dans le [README](../README.md#configuration).

## L'écran de la console

Lancée dans un terminal, la console prend tout l'écran : la conversation en
haut, la ligne de saisie en bas, et sous elle l'état de la session (mode,
modèle, coût). En quittant, le terminal retrouve ce qu'il affichait avant.

| Geste | Effet |
| --- | --- |
| `/` | ouvre la liste des commandes, filtrée à mesure qu'on tape ; ↑↓ choisit, Tab complète, Entrée valide |
| une commande suivie d'un espace | propose ce qu'elle accepte (`/remote ` : `pair`, `open`, `revoke`, `close`, `status`), avec ce que fait chaque choix |
| `@` | propose les fichiers et dossiers, dossiers d'abord ; Tab entre dans un dossier |
| Entrée | envoie ; Alt+Entrée va à la ligne |
| Échap | ferme un menu, ou interrompt le travail en cours |
| PgPréc, PgSuiv, molette | font défiler la conversation |
| ↑ ↓ | rappellent les messages déjà envoyés |
| Ctrl-C | efface la ligne ; sur une ligne vide interrompt le travail, puis, deux fois de suite, quitte |

Sous la ligne de saisie, une ligne grise dit ce que la commande en cours de
frappe attend et ce qu'elle fait. Coller plusieurs commandes d'un coup les
lance l'une après l'autre.

Quand le modèle pose une question avec des réponses proposées, elles
s'affichent dans un cadre au-dessus de la saisie : on choisit avec les
flèches et Entrée, ou d'un clic, ou on écrit sa propre réponse. Une demande
d'autorisation se règle de la même façon, par « Autoriser ce dossier » ou
« Refuser ».

`/providers` ouvre la liste des fournisseurs : en ajouter un (Anthropic,
OpenAI, Mistral, OpenRouter, Z.ai, Ollama, ou toute API compatible), coller
sa clé (elle ne s'affiche pas), cocher les modèles à garder. `/model` sans
argument règle un rôle pas à pas : le rôle, le modèle, l'effort, puis pour
quoi (cette session, ce projet, partout). Tout cela marche aussi depuis un
écran distant.

Ce qui ne se défait pas demande confirmation : `/remove`, `/remote close`,
`/remote revoke`. `/remote pair` sans nom demande le nom de l'appareil.

La console prend la souris pour que la molette fasse défiler. Pour
sélectionner du texte, maintenez Maj en glissant, comme dans tout programme
plein écran ; `/copy` copie la dernière réponse. Pour rendre la souris au
terminal : `[console] mouse = false` dans la configuration (PgPréc et PgSuiv
font alors défiler).

Sans terminal (entrée redirigée), la console lit une ligne par message et
écrit du texte simple : c'est le mode des scripts.

## Ouvrir l'accès distant, pas à pas

Par défaut, le port n'écoute que sur la machine elle-même : rien n'est exposé
tant que vous ne l'avez pas demandé. Il y a deux façons de le rendre joignable.

**Sur le même réseau** (ou un réseau privé comme un VPN) :

```
serge-code remote open --bind 0.0.0.0
serge-code remote pair telephone
```

La seconde commande affiche le jeton et les adresses de la machine
(`192.168.1.27:4780`, par exemple) : c'est ce qu'on saisit sur l'appareil.

**Depuis Internet, par un tunnel ou un proxy** (Cloudflare Tunnel, nginx,
Caddy…) : faites pointer un nom public vers le port de Serge Code, en HTTP,
WebSocket autorisé, puis notez ce nom :

```
serge-code remote open --bind 0.0.0.0 --address wss://code.example.org
serge-code remote pair telephone
```

`--bind 127.0.0.1` suffit si le tunnel tourne sur la machine elle-même, hors
conteneur. Serge Code ne configure pas le tunnel et ne dépend d'aucun : il
chiffre lui-même la conversation de bout en bout, le tunnel ne transporte que
des octets illisibles. N'ajoutez pas de page de connexion devant ce nom : un
client qui n'est pas un navigateur ne peut pas la passer, et la protection est
déjà là (seuls les appareils associés et le porteur d'un jeton valide sont
écoutés).

Ensuite : `serge-code remote` liste les appareils et montre qui est connecté,
`serge-code remote revoke NOM` en oublie un, `serge-code remote close` ferme
tout. Un appareil retient un hôte par son adresse : si l'adresse change, il
s'associe de nouveau avec un nouveau jeton.

## Publier le site de suivi

Le site montre les captures des pages, les documents et les maquettes des
projets, jamais une conversation. Chaque page garde la liste des projets sur
le côté.

Les captures sont prises par Serge Code lui-même, sous forme de versions
d'une session : V0 est le projet avant le premier changement de la session,
V1 ses pages après le premier changement, V2 après le suivant. Un changement
qui ne modifie aucune page n'ajoute pas de version. Rien n'est ajouté au
projet pour cela : des pages HTML simples sont trouvées et servies par Serge
Code, et un projet qu'il faut lancer est décrit une fois par le modèle
(gardé dans les données de Serge Code). `/captures` prend une version à la
demande. Dans la visionneuse, on choisit les versions (autant qu'on veut),
les écrans (autant de pages qu'on veut), la largeur (téléphone, tablette,
bureau), puis on les voit côte à côte, ou deux versions sous une réglette
qui se déplace à la souris, au doigt ou aux flèches. Ouvrir une version la
montre à côté de la précédente, sur les écrans qu'elle a changés. Les documents s'ouvrent dans un lecteur avec leur
sommaire. Il n'a **aucun mot de passe** et n'écoute par défaut
que sur la machine elle-même.

```
serge-code site
serge-code site --bind 0.0.0.0 --public-url https://suivi.example.org
```

La première commande dit où il est. La seconde le fait écouter sur les
réseaux de la machine et note l'adresse sous laquelle un tunnel ou un proxy le
publie : c'est celle que reçoivent les écrans distants. Le protéger est à
votre charge : placez devant ce nom la page de connexion de votre tunnel ou de
votre proxy. Le site ne répond que s'il est demandé par une adresse IP, par
`localhost` ou par le nom donné à `--public-url` ; sous un autre nom, il
répond 403.
