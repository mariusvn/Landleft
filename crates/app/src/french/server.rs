pub const ENTRIES: &[(&str, &str)] = &[
    ("port {port} is already used by another program", "le port {port} est déjà utilisé par un autre programme"),
    ("a password needs at least {count} characters", "un mot de passe doit avoir au moins {count} caractères"),
    // what an editor last did
    ("connected", "connecté"),
    ("looked at the map", "a regardé la carte"),
    ("downloaded an area", "a téléchargé une zone"),
    ("downloaded objects", "a téléchargé des objets"),
    ("looked at the history", "a consulté l'historique"),
    ("uploaded {count} objects", "a envoyé {count} objets"),
    ("uploaded {count} object", "a envoyé {count} objet"),
    // the page of the map, shown by the browser
    ("Map", "Carte"),
    ("Live", "En direct"),
    ("Connecting…", "Connexion…"),
    ("Style", "Style"),
    ("Zoom In", "Zoom avant"),
    ("Zoom Out", "Zoom arrière"),
    // login page, shown by the browser
    ("Log in", "Se connecter"),
    ("Logging in…", "Connexion…"),
    ("This page needs JavaScript, so that your password is never sent as it is.", "Cette page a besoin de JavaScript, pour que votre mot de passe ne soit jamais envoyé tel quel."),
    ("Log in to {world}", "Se connecter à {world}"),
    (
        "{program} will be able to read this world and to change it in your name, as far as your role allows.",
        "{program} pourra lire ce monde et le modifier en votre nom, dans la limite de votre rôle.",
    ),
    ("Continue as {name}", "Continuer en tant que {name}"),
    ("Name", "Nom"),
    ("Password", "Mot de passe"),
    ("Refuse", "Refuser"),
    ("Wrong name or password.", "Nom ou mot de passe incorrect."),
    ("Too many wrong passwords. Try again in {seconds} seconds.", "Trop de mots de passe incorrects. Réessayez dans {seconds} secondes."),
    ("This page is no longer valid. Log in again from your editor.", "Cette page n'est plus valable. Reconnectez-vous depuis votre éditeur."),
    (
        "This program is not known here. In JOSM, the client id is “{id}”.",
        "Ce programme n'est pas connu ici. Dans JOSM, l'identifiant client est « {id} ».",
    ),
];
