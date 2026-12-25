// The words to guess: a list of our own, everyday words only. Add yours; the day a word comes
// up changes when you do (rules.js).
"use strict";

const WORDS = `
  acorn actor adult agent alarm album alley amber angle ankle apple apron arena arrow aside
  atlas attic awake bacon badge baker basic basin beach beard beast bench berry birch birth
  blade blank blaze blend bloom board boast bonus boost booth bowls brain brake brave bread
  break brick bride brief bring brook broom brown brush build bunch burst cabin cable camel
  candy canoe cargo carol carry carve catch cause cedar chain chair chalk charm chart cheek
  cheer chess chest chief child chime choir chord cider civil claim clean clear clerk cliff
  climb clock cloth cloud clown coach coast cocoa comet comic coral couch count court cover
  crane crate cream creek crest crisp crowd crown crumb crust curry curve cycle daily dairy
  daisy dance delta depth diary diner disco ditch diver dough draft drain drama dream dress
  drift drink drive eager eagle early earth easel eight elbow elder empty enjoy entry equal
  event extra fable faint fairy faith false fancy feast fence ferry fever field final flame
  flash fleet float flock floor flour fluid flute focus force forge forty found frame fresh
  fried front frost fruit funny gamer giant glade glass globe glory glove going grace grain
  grand grape graph grass gravy great green greet grill group guard guess guest guide habit
  hairy happy harsh hatch haven heart heavy hedge hello hobby honey horse hotel house human
  humor ideal igloo image index inner input ivory jelly jewel joker juice juicy kayak knife
  knock label ladle large laser later laugh layer learn lemon level light lilac linen local
  lodge logic loose lucky lunar lunch magic major mango maple march marsh match maybe mayor
  medal melon mercy merry metal meter minor model money month moose motor mount mouse mouth
  movie music nerve never night noble noise north novel nurse oasis ocean offer olive onion
  opera orbit order organ otter outer owner paint panda panel paper party pasta paste patch
  pause peace peach pearl pedal penny phone photo piano piece pilot pizza place plain plane
  plant plate plaza point polar porch pouch power press price pride prism prize proof proud
  pulse punch pupil puppy purse quack quart queen quest quick quiet quilt quite radio raise
  ranch rapid raven reach ready relax reply rhyme rider ridge right river roast robin robot
  rocky roots round route royal ruler rural salad salsa sauce scale scarf scene scent scone
  scoop score scout seven shade shake shape share sharp sheep sheet shelf shell shine shirt
  shore short shout shrub silly skate skill skirt slate sleep slice slide slope small smart
  smell smile smoke snack snail snake snore solar solid sound south space spare spark speak
  speed spell spend spice spoon sport spray squad stage stair stamp stand start steak steam
  steel steep stick still stone stool store storm story stove straw strip study sugar sunny
  super swamp sweet swing sword syrup table tango taste teach teeth tempo tenth thank theme
  thick thing third thorn three throw thumb tiger tight tired toast today token tooth topic
  torch total touch towel tower track trade trail train treat trend trick truck trunk trust
  truth tulip tunic twice twist under union unite until upper urban usual valve vapor video
  villa vinyl visit vital vocal voice wagon waist waltz waste watch water weave wheat wheel
  where white whole windy woman world wrist write yacht young youth zebra
`.trim().split(/\s+/);
