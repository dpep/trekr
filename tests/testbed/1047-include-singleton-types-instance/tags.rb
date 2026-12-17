require "singleton"

class Tags
  include Singleton

  def uri_for(thing) = thing

  def self.all
    instance.uri_for(:all)
  end

  class << self
    delegate :uri_for, to: :instance

    def first
      tags = instance
      tags.uri_for(:first)
    end
  end
end

class SubTags < Tags
  def extra = 1
end

# Its own `Singleton`, which hands out nothing.
module Shop
  module Singleton
  end

  class Till
    include Singleton
  end
end
