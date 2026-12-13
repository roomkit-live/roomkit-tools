# Déléguer un appel sortant à un agent vocal

La première version locale relie les cinq [outils Rust et Python](telephony.md)
à RoomKit Assistant. L’agent utilise la voix de la conversation ou celle d’un
profil et reçoit sa mission dans une salle distincte.
Les [exemples](../examples/README.md#telephony-on-loopback)
et les tests d’Assistant utilisent uniquement des correspondants locaux.

> « Appelle Marie et demande-lui ses disponibilités pour vendredi. »

1. L’application recherche Marie dans le répertoire. Un nom inconnu ou
   ambigu bloque la demande.
2. Vous confirmez le numéro, le serveur et la mission. L’outil rend
   un identifiant et l’état `accepted`. La conversation continue.
3. Au décrochage, un agent vocal se présente comme l’assistant IA de Camille,
   pose la question, écoute et termine l’appel. Il ne réserve aucun créneau.
4. Le fil de départ reçoit par exemple « Marie m’a dit vendredi à 15 h ».
   Si la ligne est occupée, le fil indique ce qui s’est passé et s’arrête là.

## Essayer dans Assistant

Utiliser les trois dépôts voisins `roomkit-assistant`, `roomkit-tools` et
`roomkit`. Les nouvelles fonctions SIP dépendent encore des sources locales.
Depuis `roomkit-assistant`, avec son environnement de développement déjà
installé, lancer les tests sans trunk, clé de modèle ou microphone.

```sh
uv run --no-sync --with-editable '../roomkit[sip]' --with ../roomkit-tools \
  --with 'aiortp[g722]>=0.8.0' python -m pytest -q tests/test_phone_tools.py
```

Pour ouvrir l’application, remplacer `python -m pytest -q tests/test_phone_tools.py`
par `python -m roomkit_assistant`. Les étapes suivantes utilisent la ligne configurée.
Pour un essai local, utiliser un PBX de test sans route externe.

1. Choisir le mode vocal et la voix dans **Conversation**.
2. Ouvrir **Settings → Integrations → Tools → Phone** et activer **Allow phone calls**.
3. Indiquer le serveur SIP sans préfixe, le compte et le mot de passe éventuel.
   Assistant utilise le trousseau système. Si ce dernier est indisponible,
   le service de secrets peut enregistrer le mot de passe en clair dans QSettings.
4. Ouvrir **Advanced settings** pour changer le port du proxy (UDP 5060)
   ou le codec. **G722** est proposé par défaut. Si le trunk exige G.711,
   sélectionner **PCMU** ou **PCMA**. Un seul codec audio est proposé par
   appel. Un refus ne déclenche aucun rappel automatique.
5. Par défaut, **SIP identity (From URI)** reprend le compte et le serveur.
   Si l’opérateur fournit une identité distincte, décocher **Suggest an identity
   from the account and server** et saisir par exemple
   `sip:+15145550123@identity.example`. Le port de cette URI est facultatif.
   Ce réglage ne modifie ni le proxy de destination ni le compte Digest.
6. **Maximum call duration** règle le temps maximal après décrochage,
   de 15 à 3 600 secondes. La valeur initiale est de 120 secondes.
7. Sous **Phone agent**, garder **Conversation** ou choisir **New…** pour
   créer un profil en copiant l’agent sélectionné. **Phone agent instructions**
   personnalise la présentation et les consignes de rappel du profil. Ce texte
   facultatif est limité à 2 000 caractères. Il est communiqué au modèle
   téléphonique. Éviter d’y inscrire des données confidentielles.
8. Ajouter `Marie = 101` dans **Contacts**, une entrée par ligne. Les numéros
   internationaux commençant par `+` sont aussi acceptés directement.
9. Commencer une conversation personnelle, poser la demande ci-dessus et
   vérifier le numéro affiché. Si plusieurs profils sont disponibles, choisir
   celui de cet appel. Fermer la fenêtre de confirmation ou attendre
   45 secondes annule la demande. Un transfert exige sa propre confirmation.

Exemple d’instructions à adapter à la personne représentée et à son activité

> Présente-toi comme l’assistant vocal IA de Sylvain. Tu l’aides à organiser
> ses rendez-vous et à faire des demandes par téléphone. Si ton interlocuteur
> préfère lui parler, propose de transmettre une demande de rappel et demande
> quel moment lui conviendrait. Ne promets ni heure de rappel ni rendez-vous.

Une session gère un seul appel actif avec 30 secondes de sonnerie au maximum.
Le délai de conversation commence au décrochage. L’application coupe la ligne
à l’échéance, même si le modèle ne répond plus. Quitter la session met fin à l’appel.
La fonction est désactivée par défaut, indisponible pendant un appel rejoint
sur le bureau et exclue des tâches automatiques. Les commandes DTMF et de
transfert peuvent être désactivées séparément.

## Ce qui fonctionne en local

Depuis la racine du dépôt, avec Rust, Python 3.12 et uv, lancer le scénario
dans un environnement isolé. La commande recompile les outils du dépôt.

```sh
uv run --no-project --python 3.12 --refresh-package roomkit-tools --with . \
  --with 'roomkit[sip]==0.122.0' --with 'aiortp==0.7.0' --with numpy \
  python examples/roomkit_sip_loopback.py
```

Deux serveurs SIP sur `127.0.0.1` échangent des paquets réels. Le destinataire
impose une authentification Digest avec un secret éphémère. Le seul contact
accepté est une Marie fictive. Le modèle du chat, le modèle vocal et les
transcriptions sont simulés. Les trames audio de test traversent le codec
PCMU et le pont RTP dans les deux sens. Le scénario vérifie le contenu du
rapport reçu par le modèle et son rattachement à la réponse du chat.

| Scénario | Observation vérifiée | Résultat remis au chat |
| --- | --- | --- |
| Disponibilité | Décrochage, audio aller-retour, transcription finale du correspondant, raccrochage local | `completed` avec « Vendredi à 15 h. » |
| Occupé | Refus SIP 486 | `busy`, sans réponse inventée |
| Aucun décrochage | Invitation reçue, délai de numérotation expiré | `no_answer` |
| Décrochage puis raccrochage distant | Le correspondant entend l’agent et raccroche avant de répondre | `no_reply` |

Ces quatre cas ont été vérifiés avec RoomKit 0.121.0 et 0.122.0,
`aiosipua` 0.7.1 et `aiortp` 0.7.0. Dans l’environnement minimal testé,
le calcul du niveau audio a nécessité NumPy. Assistant l’installe déjà via
`roomkit[local-audio]`. Son projet demande RoomKit ≥ 0.122.0 et installe
`roomkit-tools` directement. L’extra `roomkit-tools[roomkit]` impose
actuellement RoomKit < 0.122. Conserver les dépendances séparées dans
Assistant. L’extra facultatif `sip` d’Assistant repose sur `roomkit[sip]`.

Un test séparé avec un composeur simulé a vérifié les refus avant l’appel.
Un contexte absent, un autre fil, un autre agent, une cible ou un objectif
modifié et des paramètres imprévus ont tous été rejetés. La répétition de
la demande autorisée n’a produit qu’une tentative.

### Touches DTMF et transfert aveugle

Le [second scénario](../examples/telephony_controls.py) relie trois points
SIP sur `127.0.0.1`. La ligne est déjà décrochée. Le correspondant reçoit
les quatre touches de `00*#` dans l’ordre. Avec `aiosipua` 0.7.1 et
`aiortp` 0.8.0, nous avons dû fournir à chaque touche un horodatage RTP
distinct pour que le correspondant reconnaisse toute la séquence.

La version locale de `SIPVoiceBackend` gère les horodatages des touches
et expose `blind_transfer()` pour envoyer un REFER. Sur réception du
REFER, le correspondant appelle lui-même le poste de destination. L’agent
attend le résultat final signalé par NOTIFY. Un succès donne `transferred`.
Si le poste est occupé (486), l’état devient `transfer_failed` et l’agent
peut encore raccrocher la ligne d’origine. Sans NOTIFY final,
l’issue reste indéterminée. Le transfert assisté reste à concevoir.

## Ce que l’on reprend de Luge

| Fonction observée dans Luge | Adaptation proposée |
| --- | --- |
| `agent_calls.py` et `recipients.py` vérifient les droits, la cible, la ligne et l’agent avant l’appel | L’application résout le contact et valide la demande avant de remettre un numéro au backend. |
| `dialer.py` et `runtime.py` créent une salle et un canal par appel. Luge peut préparer la connexion IA pendant la sonnerie | Un seul appel actif avec sa propre salle. GPT-Live se connecte pendant la sonnerie. La consigne de présentation attend le décrochage. |
| `outbound_guard.py` surveille durée, silence, messagerie et perte du média | Borner séparément la sonnerie et l’appel. Surveiller les réponses du correspondant, sans compter la voix de l’agent comme activité distante. |
| `delivery.py` rattache l’issue à la salle d’origine | Remettre un événement `call_ended` à cette conversation et garder le statut consultable si la remise échoue. |

Le backend Python de RoomKit fournit déjà `SIPVoiceBackend.dial()`,
`SIPRealtimeTransport`, `RealtimeVoiceChannel` et `kit.join()`. La gestion
des organisations, la base de données et la réception d’appels de Luge
restent hors du périmètre du premier outil.

## Vérifier une modification de RoomKit

Pour une modification du canal temps réel, comparer le comportement Python
et Rust aux sections 12.4 et 12.4.1 de la [RFC RoomKit](https://github.com/roomkit-live/roomkit-specs/blob/main/roomkit-rfc.md).
La section 12.2.1 traite de la compensation des pertes RTP. Le choix du
moment où l’agent se présente appartient à Assistant.

Le cas de la sonnerie se teste dans `tests/test_realtime_deferred_connection.py`
et `crates/roomkit-realtime/tests/session_flows.rs`. Un fournisseur en duplex
intégral peut produire du silence en attendant le transport. Ce silence initial
ne doit ni saturer la file de démarrage ni retarder le premier mot. Dès que
le transport est prêt ou qu’une première trame audible arrive, les pauses
restent intactes. Vérifier aussi que les outils attendent l’autorisation et
qu’un appel abandonné libère la session.

Depuis la racine de `roomkit-tools`, avec les dépôts voisins et leurs
dépendances de développement, lancer les contrôles suivants.

```sh
(cd ../roomkit-specs && ../roomkit/.venv/bin/python conformance/check.py --strict --rfc roomkit-rfc.md)
(cd ../roomkit && make conformance-check &&
  .venv/bin/python -m pytest -n auto --dist worksteal tests/conformance \
    tests/test_public_api.py tests/test_realtime_deferred_connection.py)
(cd ../roomkit-rs && make conformance-check api-check-pin api-parity &&
  cargo test --locked --all-features -p roomkit-realtime &&
  cargo test --locked --all-features -p roomkit --test conformance -- --show-output)
```

Comparer les fichiers `SPECS_COMMIT` et `SCENARIOS_SHA256` des deux suites.
Lire les scénarios ignorés et les échecs connus dans les résultats. Le test
Rust de la sonnerie vérifie les trames remises au transport. Le scénario
d’enregistrement des silences nécessite aussi la capacité `realtime_pipeline`.

Le rapport de parité Rust utilise la version de Python indiquée dans
`api/python/ROOMKIT_COMMIT`. Il ne vérifie pas les changements Python locaux
en attente de publication. En cas de modification de l’API publique, régénérer
les signatures avec `make api-snapshot` dans RoomKit puis synchroniser avec
`make api-sync` dans roomkit-rs une fois la révision Python publiée.
Les tests SIP sur la boucle locale restent nécessaires pour évaluer la
cadence RTP, les touches DTMF et le transfert.

## Contrat de roomkit-tools

Sur le modèle de la [délégation](agents.md), la crate Rust
`roomkit-tools-telephony` définit les schémas, les limites et les résultats,
avec un backend fourni par l’hôte. Les liaisons Python exposent les mêmes
contrats et les adaptateurs RoomKit. Chaque outil peut être activé séparément.
Le module Python `roomkit_tools.roomkit_telephony` fournit le gestionnaire
de ligne `RoomKitTelephonyBackend`. L’hôte lui fournit la résolution des
cibles, la ligne SIP, la construction vocale et la remise du résultat.

| Outil | Arguments du modèle | Effet |
| --- | --- | --- |
| `telephony_call` | `goal` et une seule cible, `contact` ou `phone_number` | Accepter une tentative en arrière-plan, rendre `call_id` et `status`. |
| `telephony_get_call_status` | `call_id` | Consulter l’état ou le résultat de cet appel dans sa conversation d’origine. |
| `telephony_hangup` | `call_id` | Annuler pendant la sonnerie ou raccrocher après décrochage. Répéter cette opération laisse l’état final intact. |
| `telephony_send_dtmf` | `call_id`, `digits` | Envoyer 1 à 32 touches (`0–9`, `*`, `#`, `A–D`). Le résultat indique combien ont été soumises au transport. |
| `telephony_blind_transfer` | `call_id` et une seule cible, `contact` ou `phone_number` | Transférer sans consultation. Vérifier l’issue si l’état est `transferring`. |

- Les adaptateurs construisent `TelephonyScope` avec la salle, le canal
  de l’agent et l’identifiant de l’invocation. L’hôte vérifie les droits
  et l’état de la ligne lors de chaque opération. Il choisit le trunk, le numéro
  présenté, l’agent, la durée maximale et la destination du rapport.
- Proposer un répertoire local de contacts autorisés pour le premier essai.
  Un nom doit donner un numéro unique. Accepter ensuite les numéros
  internationaux explicites au format E.164 selon la politique de l’hôte.
  Refuser les URI SIP et les champs supplémentaires fournis par le modèle.
- Lier chaque autorisation à la cible résolue et à l’objectif. Dédupliquer
  les invocations répétées avec l’identifiant de requête de l’hôte. En cas
  d’incertitude après envoi de l’invitation, garder un état indéterminé.
  Ne jamais rappeler automatiquement.
- Réautoriser la destination d’un transfert. Pour les menus, conserver
  les zéros initiaux et ne jamais rejouer automatiquement une séquence
  partiellement envoyée. Les arguments de l’outil peuvent apparaître dans
  des traces. Ne pas y saisir de code secret.
- Séparer l’état de la ligne du résultat de la mission. En conversation
  réelle, « allô » ou une messagerie ne donnent aucune disponibilité.
  Faire terminer l’agent avec une réponse courte étayée par les propos du
  correspondant ou une raison d’échec. Une citation peut contenir une
  erreur de transcription. Elle ne garantit pas que le correspondant
  a répondu à la question.
- Isoler le téléphone du micro, de la mémoire et des outils du bureau.
  Donner à l’agent sa mission et les commandes autorisées sur son seul
  appel (raccrochage, DTMF et éventuellement transfert aveugle).
  Traiter les propos du contact comme des données externes.
  Limiter le rapport aux informations utiles et désactiver l’enregistrement
  par défaut.

## Intégration dans roomkit-assistant

### Quelle voix utilise l’appel ?

Par défaut, les appels reprennent les choix de **Conversation** dans une session
indépendante. Le modèle ne peut choisir ni le trunk ni une autre voix.

| Mode vocal choisi dans Conversation | Ce que la nouvelle session SIP reprend |
| --- | --- |
| Realtime | Le fournisseur, le modèle et la voix via `build_realtime_provider`, avec les options du fournisseur. |
| Voice Channel | Les mêmes choix de transcription, de modèle de conversation et de synthèse vocale, y compris la voix et la langue. |

Un profil nommé peut conserver cette configuration ou choisir son propre
modèle et sa voix dans les catalogues GPT-Live, OpenAI Realtime, Gemini Live
et Grok. Il réutilise les clés déjà configurées. La sélection des réglages
s’applique aux nouvelles conversations. Le choix fait dans la fenêtre de
confirmation ne vaut que pour cet appel.

Dans le chat, Assistant relit le mode vocal enregistré, même si le texte
utilise un modèle différent. `phone_voice.py` construit les fournisseurs
avant de composer. Les modèles locaux peuvent donc demander davantage
de mémoire pendant un appel.

### Délai de réponse et audio avec GPT-Live

Après confirmation, Assistant ouvre GPT-Live en parallèle de la numérotation
SIP. La mission et les instructions sont donc envoyées au fournisseur dès
cette étape. Les secondes de sonnerie peuvent être facturées même sans
décrochage. Par défaut, Assistant demande aussi la présentation pendant la
sonnerie. RoomKit conserve l’audio en mémoire jusqu’au décrochage et le
jette en cas d’échec ou d’annulation. Décocher **Prepare the GPT-Live
greeting while ringing** dans **Advanced settings** conserve la connexion
anticipée et retarde la demande de présentation jusqu’au décrochage.
Si la personne répond immédiatement, RoomKit conserve le début
de sa réponse dans un tampon pendant la connexion du modèle.

Sur cette ligne, le tampon de réception s’adapte aux variations de délai.
À l’envoi, RoomKit accumule jusqu’à 220 ms avant de commencer la lecture,
puis envoie des trames de 20 ms avec 20 ms d’avance. Cette réserve lisse
les arrivées irrégulières des blocs du modèle.

Pour vérifier un essai, chercher ces champs dans les journaux.

- `preconnected=True` indique que GPT-Live était prêt avant le décrochage.
- `greeting_buffered=True` indique qu’une première trame vocale était déjà prête.
- `answer_to_ready_ms` mesure le délai entre le décrochage et la disponibilité
  du canal vocal, y compris la mise en place de la ligne.
- `answer_to_audio_ms` va jusqu’à la première trame active émise en RTP,
  silences exclus. Le délai du réseau et du téléphone reste à ajouter.
- Dans `IN`, `concealed` compte les trames audio reconstituées à la réception.
  Comparer avec `late_dropped` (paquets arrivés trop tard) et `rtp_lost`
  (pertes estimées à partir des numéros de séquence). La section `RR` décrit
  le trajet de l’agent vers le correspondant, vu par le récepteur distant.

### Retour à la conversation

L’agent téléphonique peut terminer la mission avec une citation exacte
(`finish_phone_call`) ou raccrocher directement (`telephony_hangup` sans
identifiant de ligne). Avec GPT-Live, les deux commandes sont décrites au
modèle vocal et exposées au modèle qui exécute ses outils. Les outils du
bureau restent hors de cette session.

En Realtime, l’agent laisse jusqu’à deux secondes pour terminer sa réponse
et envoyer les dernières trames audio avant de raccrocher. La limite de durée
de l’appel reste prioritaire.

Si le correspondant raccroche en premier, l’application attend que le canal
achève de traiter les dernières transcriptions reçues. Une réponse citée seule
doit reprendre la dernière réplique complète du correspondant. Si la citation
est partielle, absente ou suivie d’une correction, le rapport conserve les
propos récents dans l’ordre, jusqu’à 16 répliques et 4 096 octets UTF-8.
Cette partie du rapport peut être conservée dans l’historique du fil demandeur.
L’agent principal résume les éléments utiles et signale les informations
manquantes. Un appel décroché sans propos exploitables (`no_reply`) se
distingue d’un appel sans décrochage (`no_answer`).

Le rapport et les consultations ultérieures de l’état de l’appel précisent
la mission, le profil utilisé, la durée après décrochage, l’origine de la
fin de l’appel et le nombre de répliques. Le champ `availability` contient
jusqu’à quatre citations sur les disponibilités. `callback_request` reprend
une demande de rappel. Chaque citation fournie par l’agent doit correspondre
à une réplique finale complète du destinataire. Un champ vide indique que
l’information reste à confirmer. Une demande de rappel ne déclenche aucun appel.

`phone_tools.py` remet le résultat sous forme d’événement `REPORT` de
source `phone` et de type `call_ended`. En Realtime, le rapport vise
la session vocale d’origine. En Voice Channel, le canal IA le reçoit et
peut le commenter à voix haute. Pour un chat, le gestionnaire vérifie
l’événement parent de la réponse, le fil et l’identifiant de l’appel
avant d’afficher le message de suivi. La fermeture de la session supprime
le registre en mémoire et empêche toute remise dans une autre conversation.

Les tests d’Assistant vérifient les quatre combinaisons de demande écrite
ou vocale et de mode Realtime ou Voice Channel. Les modèles sont simulés.
Le transport SIP et les paquets RTP passent par la boucle locale. Dans les
scénarios lancés depuis une conversation vocale, le serveur SIP réclame une
authentification Digest avec un mot de passe éphémère. Les tests vérifient
que ce secret ne figure ni dans les échanges des modèles ni dans les reçus.
Le correspondant vérifie aussi l’identité reçue et n’accepte que le codec
attendu. G722 utilise de l’audio à 16 kHz. PCMU et PCMA utilisent 8 kHz.
Le réseau de l’opérateur peut transcoder la voix sur le reste du trajet.

## Avant une ligne réelle

La première version utilise IPv4, SIP sur UDP et RTP avec authentification
Digest facultative sur l’invitation sortante. Elle suppose que le serveur
accepte les appels directs et sait joindre l’adresse média annoncée.
Les trunks exigeant REGISTER, TLS ou SRTP nécessitent un autre raccordement.
La disponibilité du transfert dépend de la prise en charge de REFER et NOTIFY.

Restent à vérifier sur une ligne de test autorisée le routage derrière un
routeur, la qualité de la voix, le délai du premier mot, la messagerie et
la fidélité des transcriptions avec un modèle réel. Le transfert assisté
reste prévu pour une étape ultérieure.
