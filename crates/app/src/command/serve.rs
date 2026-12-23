//! `landleft serve`: the server without the window.

use super::{read_style, tile_file, Command, Outcome, Words};
use crate::claim;
use i18n::tr;
use map::{Fonts, Icons, TileLimits, Tiles};
use server::{Certificate, Extras, Limits, Options, Reach, Server};
use session::{Guests, Host};
use std::path::PathBuf;
use std::sync::Arc;
use store::World;

pub const USAGE: &str = "       landleft serve <world.landleft> [--port 8080] [--network [--open-reading]] [--style <atlas|chart|night|file.style>]
                      [--certificate chain.pem --key key.pem] [--cores N] [--tile-memory MB] [--max-area 0.25] [--max-nodes 50000]";

#[derive(Clone, PartialEq, Debug)]
pub struct Serve {
    pub world: PathBuf,
    pub options: Options,
    /// None: the styles of the world.
    pub style: Option<String>,
    /// PEM files: the chain, then the key.
    pub certificate: Option<(PathBuf, PathBuf)>,
    pub cores: Option<usize>,
    /// Megabytes.
    pub tile_memory: Option<u64>,
}

pub fn parse(mut words: Words) -> Result<Command, String> {
    let mut options = Options { reach: if words.flag("--network") { Reach::Network } else { Reach::ThisComputer }, open_reading: words.flag("--open-reading"), ..Default::default() };
    if options.open_reading && options.reach == Reach::ThisComputer {
        return Err("--open-reading: only with --network".into());
    }
    options.port = words.number("--port", .., "a number from 0 to 65535")?.unwrap_or(options.port);
    let limits = Limits::default();
    options.limits = Limits {
        area: words.number("--max-area", 0.000_001..=64_800.0, "a number of square degrees")?.unwrap_or(limits.area),
        nodes: words.number("--max-nodes", 1.., "a number of nodes")?.unwrap_or(limits.nodes),
    };
    let certificate = match (words.value("--certificate")?, words.value("--key")?) {
        (Some(chain), Some(key)) => Some((chain.into(), key.into())),
        (None, None) => None,
        _ => return Err("--certificate and --key go together".into()),
    };
    let (style, cores, tile_memory) = (words.value("--style")?, words.number("--cores", 1..=1024, "a number of cores")?, words.number("--tile-memory", 1..=1 << 30, "a number of megabytes")?);
    let [world] = words.exactly()?;
    Ok(Command::Serve(Serve { world: world.into(), options, style, certificate, cores, tile_memory }))
}

pub fn run(serve: Serve) -> Outcome {
    let certificate = serve.certificate.as_ref().map(|(chain, key)| Certificate::read(chain, key)).transpose()?;
    let is_secure = certificate.is_some();
    let style = serve.style.as_deref().map(read_style).transpose()?;
    let _claim = serve.world.exists().then(|| claim::claim(&serve.world)).transpose()?;
    let world = Arc::new(World::open(&serve.world)?);
    let usual = TileLimits::default();
    let limits = TileLimits { file: tile_file(), cores: serve.cores.unwrap_or(usual.cores), memory: serve.tile_memory.map_or(usual.memory, |megabytes| megabytes << 20), ..usual };
    let tiles = Arc::new(Tiles::with(world.clone(), style, Fonts::usual(), Icons::default(), limits)?);
    let (settings, open_owners) = {
        let snapshot = world.read()?;
        let owners: Vec<String> = snapshot.users()?.into_iter().filter(server::needs_no_password).map(|user| user.name).collect();
        (snapshot.settings()?, owners)
    };
    // a limit that is not given, or is the usual one, is for the world to choose
    let (asked, of_world, usual) = (serve.options.limits, Limits::of(&settings), Limits::default());
    let limits = Limits { area: if asked.area == usual.area { of_world.area } else { asked.area }, nodes: if asked.nodes == usual.nodes { of_world.nodes } else { asked.nodes } };
    let host = Host::open(world.clone())?;
    host.follow(&tiles);
    let guests = Guests::new(host);
    let server = Server::start_with(world.clone(), Options { limits, ..serve.options }, Extras { tiles: Some(tiles), guests: Some(guests), certificate, ..Default::default() })?;
    if !is_secure {
        // a certificate is not made for the address of this computer
        claim::invite(&world, &server.address());
    }
    println!("{}", tr!("{world} is served at {address}", world = settings.name, address = server.address()));
    if serve.options.reach == Reach::Network {
        match server.network_address() {
            Some(address) => println!("{}", tr!("For the other computers: {address}", address = address)),
            None => println!("{}", tr!("This computer has no network: nobody else can reach it")),
        }
        for owner in open_owners {
            println!("{}", tr!("{name} has no password and can only log in from this computer. To set one: landleft password", name = owner));
        }
        if !is_secure {
            println!("{}", tr!("Passwords travel unprotected: over the internet, give a certificate with --certificate and --key"));
        }
    }
    println!("{}", tr!("Press Ctrl+C to stop"));
    server.run_until_interrupted()?;
    println!("{}", tr!("Server stopped"));
    Ok(())
}
