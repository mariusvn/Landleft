//! OpenStreetMap's own tags, as far as this program tells them from invented ones: those its styles and `shape::rules` speak of.

use crate::shape::Geometry::{self, Area, Line, Point};

pub struct KnownTag {
    pub key: &'static str,
    pub value: &'static str,
    /// In English; for `i18n::translate`.
    pub name: &'static str,
    pub geometry: Geometry,
}

macro_rules! tags {
    ($($geometry:ident $key:literal $value:literal $name:literal,)*) => { &[$(KnownTag { key: $key, value: $value, name: $name, geometry: $geometry },)*] };
}

/// The usual ones by subject, named as those of the styles.
pub const KNOWN_TAGS: &[(&str, &[KnownTag])] = &[
    (
        "Water",
        tags!(
            Line "waterway" "river" "River",
            Line "waterway" "canal" "Canal",
            Line "waterway" "stream" "Stream",
            Line "waterway" "ditch" "Ditch",
            Line "waterway" "drain" "Drain",
            Line "waterway" "dam" "Dam",
            Line "waterway" "weir" "Weir",
            Area "waterway" "dock" "Dock",
            Line "natural" "coastline" "Coastline",
            Area "natural" "water" "Lake or pond",
            Area "natural" "wetland" "Wetland",
            Area "natural" "bay" "Bay",
            Point "natural" "spring" "Spring",
            Area "landuse" "reservoir" "Reservoir",
            Area "landuse" "basin" "Basin",
            Area "leisure" "swimming_pool" "Swimming pool",
        ),
    ),
    (
        "Land",
        tags!(
            Area "landuse" "residential" "Residential area",
            Area "landuse" "commercial" "Commercial area",
            Area "landuse" "retail" "Shopping area",
            Area "landuse" "industrial" "Industrial area",
            Area "landuse" "farmland" "Farmland",
            Area "landuse" "farmyard" "Farmyard",
            Area "landuse" "forest" "Managed forest",
            Area "landuse" "meadow" "Meadow",
            Area "landuse" "grass" "Grass",
            Area "landuse" "orchard" "Orchard",
            Area "landuse" "vineyard" "Vineyard",
            Area "landuse" "allotments" "Allotments",
            Area "landuse" "cemetery" "Cemetery",
            Area "landuse" "quarry" "Quarry",
            Area "landuse" "military" "Military area",
            Area "landuse" "railway" "Railway land",
            Area "natural" "wood" "Wood",
            Area "natural" "scrub" "Scrub",
            Area "natural" "heath" "Heath",
            Area "natural" "grassland" "Grassland",
            Area "natural" "beach" "Beach",
            Area "natural" "sand" "Sand",
            Area "natural" "bare_rock" "Bare rock",
            Area "natural" "scree" "Scree",
            Area "natural" "glacier" "Glacier",
            Line "natural" "cliff" "Cliff",
            Line "natural" "ridge" "Ridge",
            Line "natural" "tree_row" "Tree row",
            Point "natural" "tree" "Tree",
            Point "natural" "peak" "Peak",
            Point "natural" "volcano" "Volcano",
            Area "leisure" "park" "Park",
            Area "leisure" "garden" "Garden",
            Area "leisure" "golf_course" "Golf course",
            Area "leisure" "nature_reserve" "Nature reserve",
            Area "leisure" "pitch" "Sports pitch",
            Area "leisure" "playground" "Playground",
            Area "leisure" "stadium" "Stadium",
            Area "leisure" "sports_centre" "Sports centre",
        ),
    ),
    (
        "Buildings",
        tags!(
            Area "building" "yes" "Building",
            Area "building" "house" "House",
            Area "building" "apartments" "Apartment building",
            Area "building" "church" "Church building",
            Area "building" "industrial" "Industrial building",
            Area "building" "commercial" "Commercial building",
            Line "barrier" "wall" "Wall",
            Line "barrier" "fence" "Fence",
            Line "barrier" "hedge" "Hedge",
            Line "barrier" "city_wall" "City wall",
            Point "barrier" "gate" "Gate",
        ),
    ),
    (
        "Roads",
        tags!(
            Line "highway" "motorway" "Motorway",
            Line "highway" "trunk" "Trunk road",
            Line "highway" "primary" "Primary road",
            Line "highway" "secondary" "Secondary road",
            Line "highway" "tertiary" "Tertiary road",
            Line "highway" "unclassified" "Minor road",
            Line "highway" "residential" "Residential road",
            Line "highway" "living_street" "Living street",
            Line "highway" "pedestrian" "Pedestrian street",
            Line "highway" "service" "Service road",
            Line "highway" "track" "Track",
            Line "highway" "cycleway" "Cycleway",
            Line "highway" "footway" "Footway",
            Line "highway" "path" "Path",
            Line "highway" "steps" "Steps",
            Point "highway" "bus_stop" "Bus stop",
            Point "highway" "crossing" "Pedestrian crossing",
            Point "highway" "traffic_signals" "Traffic signals",
            Area "amenity" "parking" "Car park",
            Line "route" "ferry" "Ferry",
        ),
    ),
    (
        "Rail",
        tags!(
            Line "railway" "rail" "Railway line",
            Line "railway" "tram" "Tram line",
            Line "railway" "subway" "Underground line",
            Line "railway" "light_rail" "Light rail",
            Line "railway" "narrow_gauge" "Narrow gauge line",
            Point "railway" "station" "Railway station",
            Point "railway" "halt" "Railway halt",
            Point "railway" "tram_stop" "Tram stop",
            Point "railway" "level_crossing" "Level crossing",
            Line "aerialway" "cable_car" "Cable car",
            Line "aerialway" "chair_lift" "Chair lift",
            Area "aeroway" "aerodrome" "Airport",
            Line "aeroway" "runway" "Runway",
            Line "aeroway" "taxiway" "Taxiway",
            Area "aeroway" "terminal" "Airport terminal",
            Line "power" "line" "Power line",
            Point "power" "tower" "Power tower",
            Area "power" "substation" "Substation",
        ),
    ),
    (
        "Boundaries",
        tags!(
            Area "boundary" "administrative" "Administrative boundary",
            Area "boundary" "national_park" "National park",
            Area "boundary" "protected_area" "Protected area",
        ),
    ),
    (
        "Places",
        tags!(
            Point "place" "country" "Country",
            Point "place" "state" "State",
            Point "place" "region" "Region",
            Point "place" "city" "City",
            Point "place" "town" "Town",
            Point "place" "village" "Village",
            Point "place" "hamlet" "Hamlet",
            Point "place" "suburb" "Suburb",
            Point "place" "neighbourhood" "Neighbourhood",
            Point "place" "locality" "Locality",
            Area "place" "island" "Island",
            Area "place" "square" "Town square",
        ),
    ),
    (
        "Points of interest",
        tags!(
            Area "amenity" "school" "School",
            Area "amenity" "university" "University",
            Area "amenity" "hospital" "Hospital",
            Point "amenity" "pharmacy" "Pharmacy",
            Point "amenity" "place_of_worship" "Place of worship",
            Point "amenity" "townhall" "Town hall",
            Point "amenity" "library" "Library",
            Point "amenity" "theatre" "Theatre",
            Point "amenity" "cinema" "Cinema",
            Point "amenity" "restaurant" "Restaurant",
            Point "amenity" "cafe" "Café",
            Point "amenity" "bar" "Bar",
            Point "amenity" "bank" "Bank",
            Point "amenity" "post_office" "Post office",
            Point "amenity" "police" "Police station",
            Point "amenity" "fire_station" "Fire station",
            Area "amenity" "marketplace" "Marketplace",
            Point "amenity" "fuel" "Fuel station",
            Point "amenity" "fountain" "Fountain",
            Point "amenity" "bench" "Bench",
            Point "shop" "supermarket" "Supermarket",
            Point "shop" "bakery" "Bakery",
            Point "tourism" "hotel" "Hotel",
            Point "tourism" "museum" "Museum",
            Point "tourism" "attraction" "Attraction",
            Point "tourism" "viewpoint" "Viewpoint",
            Area "tourism" "camp_site" "Camp site",
            Point "historic" "castle" "Castle",
            Point "historic" "ruins" "Ruins",
            Point "historic" "monument" "Monument",
            Point "man_made" "lighthouse" "Lighthouse",
            Point "man_made" "windmill" "Windmill",
            Point "man_made" "water_tower" "Water tower",
            Line "man_made" "pier" "Pier",
            Line "man_made" "breakwater" "Breakwater",
        ),
    ),
];

/// The other values these keys commonly have, separated by spaces. A key without values takes any.
const OTHER_VALUES: &[(&str, &str)] = &[
    ("addr:interpolation", ""),
    ("advertising", ""),
    ("aerialway", "gondola drag_lift mixed_lift t-bar j-bar platter magic_carpet rope_tow zip_line goods station pylon"),
    ("aeroway", "apron heliport helipad taxilane hangar gate stopway navigationaid holding_position windsock parking_position jet_bridge"),
    (
        "amenity",
        "waste_basket post_box recycling telephone bicycle_parking drinking_water toilets shelter atm charging_station parcel_locker public_bookcase bbq water_point vending_machine motorcycle_parking bicycle_repair_station \
         waste_disposal waste_transfer_station parking_entrance parking_space clock hunting_stand letter_box shower watering_place vacuum_cleaner reception_desk compressed_air car_sharing grave_yard doctors clinic dentist \
         social_facility car_wash car_rental grit_bin arts_centre community_centre courthouse prison college kindergarten embassy casino public_bath public_building bus_station ferry_terminal bicycle_rental taxi veterinary \
         conference_centre events_venue exhibition_centre childcare social_centre crematorium monastery studio driving_school language_school music_school internet_cafe boat_rental vehicle_inspection pub fast_food ice_cream \
         biergarten food_court nightclub bureau_de_change nursing_home ranger_station",
    ),
    (
        "barrier",
        "retaining_wall guard_rail bollard lift_gate swing_gate sliding_gate wicket_gate hampshire_gate kissing_gate cycle_barrier motorcycle_barrier block kerb stile entrance toll_booth cattle_grid chain jersey_barrier \
         turnstile full-height_turnstile ditch handrail rope cable_barrier log debris planter height_restrictor bump_gate tank_trap border_control yes",
    ),
    (
        "boundary",
        "political postal_code census statistical local_authority religious_administration historic forest forest_compartment hazard maritime timezone urban limited_traffic_zone low_emission_zone place civil vice_county \
         water_protection_area public_transport police judicial disused educational political_fraction disputed local_government electoral natural cadastral civil_defense aboriginal_lands lot",
    ),
    (
        "building",
        "residential detached semidetached_house terrace garage garages shed hut roof farm farm_auxiliary barn stable cowshed greenhouse retail office warehouse school university hospital kindergarten hotel public civic \
         government cathedral chapel mosque synagogue temple castle ruins construction service train_station transportation sports_hall static_caravan cabin bungalow dormitory silo storage_tank carport kiosk supermarket \
         manufacture collapsed parking pavilion grandstand stadium bunker tower water_tower",
    ),
    ("craft", ""),
    ("emergency", ""),
    ("golf", ""),
    (
        "highway",
        "motorway_link trunk_link primary_link secondary_link tertiary_link road bridleway corridor via_ferrata raceway busway escape construction proposed stop give_way turning_circle turning_loop mini_roundabout \
         motorway_junction street_lamp speed_camera speed_display passing_place milestone elevator toll_gantry traffic_mirror emergency_bay ladder trailhead cyclist_waiting_aid platform stop_line rest_area services \
         traffic_sign abandoned razed no",
    ),
    ("historic", ""),
    ("indoor", ""),
    ("information", ""),
    (
        "landuse",
        "aquaculture education religious greenhouse_horticulture flowerbed shrubs greenfield recreation_ground village_green port landfill construction brownfield salt_pond salt_marsh plant_nursery winter_sports garages \
         logging institutional",
    ),
    (
        "leisure",
        "marina outdoor_seating bleachers dog_park common horse_riding miniature_golf fitness_station fitness_centre track water_park slipway picnic_table firepit sports_hall ice_rink bandstand bird_hide resort \
         dance adult_gaming_centre amusement_arcade fishing schoolyard",
    ),
    (
        "man_made",
        "embankment dyke tower mast chimney wind_turbine telescope crane watermill cross obelisk groyne bridge pipeline surveillance street_cabinet manhole utility_pole survey_point monitoring_station storage_tank silo \
         water_well water_tap flagpole antenna beacon planter reservoir_covered pump pumping_station marker maypole advertising insect_hotel beehive snow_cannon gasometer works wastewater_plant water_works cutline \
         tailings_pond adit mineshaft petroleum_well kiln",
    ),
    ("military", ""),
    (
        "natural",
        "strait cape cave_entrance waterfall geyser hot_spring rock stone shingle blockfield mountain_range massif hill valley plateau plain peninsula isthmus desert gorge saddle shoal dune fell tundra shrub shrubbery \
         tree_stump plant mud arete reef sinkhole crevasse earth_bank gully ridge_line tree_group land sea",
    ),
    ("office", ""),
    (
        "place",
        "continent province county district municipality quarter borough isolated_dwelling farm city_block block plot sea ocean archipelago islet",
    ),
    ("playground", ""),
    (
        "power",
        "minor_line cable generator transformer plant pole heliostat cable_distribution_cabinet marker switch portal terminal connection catenary_mast insulator compensator converter busbar bay",
    ),
    ("public_transport", "platform station stop_position stop_area entrance"),
    (
        "railway",
        "monorail funicular preserved miniature disused abandoned construction razed proposed platform crossing tram_level_crossing tram_crossing railway_crossing switch signal buffer_stop stop milestone subway_entrance \
         train_station_entrance derail owner_change radio junction site yard service_station vacancy_detection facility defect_detector isolated_track_section platform_edge turntable traverser",
    ),
    ("route", ""),
    ("shop", ""),
    ("sport", ""),
    (
        "tourism",
        "information hostel guest_house motel apartment chalet artwork picnic_site caravan_site camp_pitch theme_park zoo aquarium gallery alpine_hut wilderness_hut trail_riding_station",
    ),
    ("water", ""),
    ("waterway", "brook tidal_channel riverbank lock_gate waterfall boatyard fuel dock pressurised fish_pass turning_point rapids sluice_gate"),
];

/// Keys that describe a thing and never name one: any value will do. Neither do those with a ":".
const DESCRIBING_KEYS: &str = "abutters access admin_level aerodrome animated area armrest artwork_type atm backrest barrier_type bench bicycle bicycle_parking bicycle_rental bin bic boat bollard border_type bridge brand building_passage bus busway button_operated cable cables capacity castle_type cemetery \
    circuits clothes collection_times colour computer condition construction conveying country covered crop crossing crossing_ref cuisine cutting cycleway delivery denomination departures_board design designation destination diet direction dispensing display \
    disused door drive_through duration electrified ele embankment end_date enforcement entrance est_width fee female fence_type fireplace fixme flood_prone flow_direction foot footway ford frequency fuel garden gauge generation \
    genus grassland handrail hazard healthcare hedge height heritage hgv horse iata icao import importance incline indoor_seating intermittent internet_access inscription junction kerb label lamp_mount lamp_type land_property lane_markings lanes language \
    layer leaf_cycle leaf_type length line_management luminous level line lit location lock male manufacturer mapillary material maxheight maxlength maxspeed maxweight maxwidth max_age meadow memorial message microbrewery min_age min_height mofa moped motorcar \
    motorcycle motor_vehicle mountain_pass name narrow network noexit noname note number oneway opening_hours operator orchard organic outdoor_seating park_ride parking parking_space passenger_information_display passenger_lines payment phone population \
    position post_office postal_code produce product protect_class protection_title railway_crossing ramp recycling_type reason ref reference_point religion reservation reservoir_type residential resource restriction role roundtrip route_master roof rooms sac_scale seasonal \
    second_hand segregated self_service service shelter shelter_type sidewalk size smoking smoothness social_facility source species stars start_date status step_count stop structure substance supervised substation support surface \
    surveillance tactile_paving takeaway target taxon theatre toilets toll tomb tower track terrace topology tram trail_visibility tracktype traffic_calming traffic_sign traffic_signals trees tunnel turn type unisex usage usability vegetarian vehicle vending visibility voltage \
    wall waste water_source website wetland wheelchair wheelchair width wires wood works zone";

pub fn known_tag(key: &str, value: &str) -> Option<&'static KnownTag> {
    KNOWN_TAGS.iter().flat_map(|group| group.1).find(|tag| tag.key == key && tag.value == value)
}

/// Whether this key of OpenStreetMap says what a thing is, unlike those that describe it and those it does not have.
pub fn names_things(key: &str) -> bool {
    OTHER_VALUES.iter().any(|known| known.0 == key)
}

/// Whether OpenStreetMap has this tag, or it only describes something: nothing to add to a dictionary.
pub fn is_known(key: &str, value: &str) -> bool {
    let has_word = |words: &str, word: &str| words.split_whitespace().any(|known| known == word);
    if value == "no" {
        return true;
    }
    match OTHER_VALUES.iter().find(|known| known.0 == key) {
        Some((_, others)) => others.is_empty() || value == "yes" || has_word(others, value) || known_tag(key, value).is_some(),
        None => key.contains(':') || has_word(DESCRIBING_KEYS, key),
    }
}

/// What to fill in for OpenStreetMap's own tags, by key: another key, and what it takes (see `Field::kind`).
pub fn known_fields(key: &str) -> &'static [(&'static str, &'static str)] {
    match key {
        "highway" => &[("name", ""), ("ref", ""), ("surface", "asphalt;concrete;paving_stones;cobblestone;gravel;ground"), ("maxspeed", "number"), ("lanes", "number"), ("oneway", "yes/no"), ("lit", "yes/no"), ("width", "metres")],
        "railway" => &[("name", ""), ("ref", ""), ("gauge", "number"), ("electrified", "yes/no"), ("maxspeed", "number")],
        "waterway" => &[("name", ""), ("width", "metres"), ("boat", "yes/no"), ("intermittent", "yes/no")],
        "building" => &[("name", ""), ("building:levels", "number"), ("height", "metres"), ("addr:housenumber", ""), ("addr:street", "")],
        "amenity" | "shop" | "tourism" | "leisure" | "office" | "craft" => &[("name", ""), ("operator", ""), ("opening_hours", ""), ("website", "")],
        "place" => &[("name", ""), ("population", "number")],
        "barrier" => &[("height", "metres"), ("material", "")],
        "boundary" => &[("name", ""), ("admin_level", "2;3;4;5;6;7;8;9;10")],
        "natural" => &[("name", ""), ("ele", "metres")],
        _ => &[("name", "")],
    }
}
