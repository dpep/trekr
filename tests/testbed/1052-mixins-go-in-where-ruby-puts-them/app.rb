module Loud
  def speak = "loud"
end

module Quiet
  def speak = "quiet"
end

module Polite
  prepend Quiet
  def speak = "polite"
end

class Horn
  include Loud, Quiet
end

class Bell
  prepend Quiet, Loud
  def speak = "bell"
end

class Siren
  extend Loud, Quiet
end

# Quiet is there already, so Polite goes in behind it.
class Clerk
  include Quiet
  include Polite
end

class Base
  extend Loud
  def self.speak = "base"
end

# Base's side has Loud already: a no-op.
class Derived < Base
  extend Loud
end

Horn.new.speak
Bell.new.speak
Siren.speak
Clerk.new.speak
Derived.speak
