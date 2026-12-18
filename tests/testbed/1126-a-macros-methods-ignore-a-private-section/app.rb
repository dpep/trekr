require "forwardable"

class Item < ActiveRecord::Base
  extend Forwardable

  private

  belongs_to :owner
  has_many :parts
  scope :live, -> { where(live: true) }
  delegate :label, to: :owner
  def_delegators :parts, :size
  attribute :flag, :boolean
  store_accessor :data, :color
  attr_reader :secret
  def own; end
end

class Owner < ActiveRecord::Base
  def go
    item = Item.new
    item.owner
    item.parts
    Item.live
    item.label
    item.size
    item.flag
    item.color
    item.secret
    item.own
  end
end
