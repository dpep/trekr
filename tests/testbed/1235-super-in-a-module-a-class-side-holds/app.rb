module Persistence
  module ClassMethods
    def _insert_record(values); values; end
  end
end

class Base
  extend Persistence::ClassMethods
end

module SafeInsert
  extend ActiveSupport::Concern

  class_methods do
    def _insert_record(values)
      super
    end
  end
end

class Status < Base
  include SafeInsert
end

module Loud
  def shout; super; end
end

class Speaker
  def self.shout; end
end

class Crier < Speaker
  extend Loud
end

module Polite
  def greet; super; end
end

class Person
  def greet; end
end

class Guest < Person
  include Polite
end
class Herald < Crier
end
