module First
  extend ActiveSupport::Concern
  module ClassMethods
    def label = :first
  end
end

module Second
  extend ActiveSupport::Concern
  module ClassMethods
    def label = :second
  end
end

module Both
  extend ActiveSupport::Concern
  prepend First
  prepend Second
end

class Report
  include Both

  def self.show = label
end

# Not a concern, so `First` extends this and not what includes it.
module Plain
  prepend First
end

class Base
  def self.label = :base
end

class Sheet < Base
  include First, Plain

  def self.show = label
end

# Prepended, they go ahead of the class's own.
class Ledger
  prepend First

  def self.label = :ledger
  def self.show = label
end

module Named
  extend ActiveSupport::Concern

  def label = :named
end

module Titled
  extend ActiveSupport::Concern
  include Named
end

# An `extend` brings none of the concerns `Titled` includes.
class Draft < Base
  extend Titled

  def self.show = label
end
