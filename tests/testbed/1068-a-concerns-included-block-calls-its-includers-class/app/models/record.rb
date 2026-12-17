class Record
  def self.on_save(&block) = (@hooks ||= []) << block

  def self.never; end
end

module Tracked
  extend ActiveSupport::Concern

  included do
    on_save { 1 }
  end

  prepended do
    on_save { 2 }
  end
end

class Order < Record
  include Tracked
end
